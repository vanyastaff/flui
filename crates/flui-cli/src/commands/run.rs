//! Run command for executing FLUI applications.
//!
//! Two hot-reload modes share one development loop ([`dev_loop`]):
//!
//! - **Process restart** (default): watch `src/`; on change rebuild beside
//!   the running app and replace it with the executable the build wrote, when
//!   the build succeeded and changed it.
//! - **Worker host** (`flui.toml` `[hot_reload]`): watch worker UI sources,
//!   rebuild `cdylib` only, stage it and name it and its version in the
//!   `.flui_worker_plugin` manifest; the host reassembles in-process.
//!
//! The loop multiplexes four event sources — file changes, hot-keys from the
//! terminal (`r` reload, `R` restart, `c` clear, `h` help, `q` quit), Ctrl-C,
//! and the child exiting — and guarantees the child is stopped before the
//! command returns, whichever of them ends the session. In `--json` mode the
//! same loop narrates itself as `run.*` events and forwards the app's stdout
//! line by line as `run.app.log` so a tool driving `flui run` sees everything
//! on one machine-readable stream.

use crate::agent::browser::launch::{LaunchError, LaunchedBrowser};
use crate::agent::browser::relay::Relay;
use crate::agent::browser::{self, Dialect};
use crate::agent::build_report::{self, BuildReporter};
use crate::agent::reload_outcome::{OUTCOME_DEADLINE, OutcomeWatch, Settled};

/// How long a build waits, before it is handed to the running host, for the host's agent to take
/// the run's subscription: a host still starting takes it within this.
const SUBSCRIBE_WAIT: Duration = Duration::from_secs(5);
use crate::agent::supervisor::{ReloadRequest, RunEndpoint};
use crate::agent::{self, Session};
use crate::build::web_page::WebPage;
use crate::build::{BuilderContextBuilder, Platform, Profile, WebBuilder};
use crate::config::{FluiConfig, HotReloadConfig};
use crate::error::{CliError, CliResult, ResultExt};
use crate::serve::DevServer;
use crate::ui;
use crate::watch::SourceWatcher;
use console::style;
use flui_protocol::build::{BuildState, Diagnostics};
use flui_protocol::reload::{
    KeptBody, ReloadReason, ReloadReport, ReloadTier, Reloaded, ViewsBehind,
};
use std::io::BufRead;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Once};
use std::time::{Duration, Instant};

mod dev_dylib;
pub(crate) use dev_dylib::image_compile;
mod image_session;
mod kept_code;
mod launch;
mod placement;
mod process_restart;
mod shape;
mod staged;
mod statics;

use process_restart::ProcessRestart;

/// Execute the run command.
///
/// When `hot_reload` is true (and not in release mode), watches the project's
/// sources and rebuilds/restarts (or hot-reloads the worker) on change.
pub(crate) fn execute(
    device: Option<String>,
    release: bool,
    hot_reload: bool,
    profile: Option<String>,
    verbose: bool,
    options: RunOptions,
) -> CliResult<()> {
    let RunOptions {
        web,
        agent,
        build_overlay,
        register_associations,
    } = options;
    // `--profile release` is `--release` on every target and in every step below: one mode
    // decides the cargo profile, the ceiling, hot reload and the overlay (ADR-0398 §2).
    let release = crate::build::Profile::of_run(release, profile.as_deref())
        == crate::build::Profile::Release;
    let profile = profile.filter(|_| !release);
    let mode = if release { "release" } else { "debug" };
    ui::intro(style(" flui run ").on_green().black())?;
    ui::info(format!("Mode: {}", style(mode).cyan()))?;

    let project = ensure_flui_project()?;
    crate::config::sync_app_id_env_for_current_project()?;

    let target = resolve_target(device.as_deref())?;
    ui::info(format!("Target device: {}", style(target.label()).cyan()))?;
    // A run that rebuilds on saves serves its reloads too (ADR-0401 §2): a desktop application,
    // an Android device or a browser, with hot reload (`--agent` refuses a worker project).
    let serves_reloads = hot_reload && !release;
    let (agent, run_endpoint) = if agent {
        let (session, run_endpoint) = start_agent_session(
            &project,
            &target,
            release,
            profile.as_deref(),
            serves_reloads,
        )?;
        (Some(session), run_endpoint)
    } else {
        (None, None)
    };
    ui::emit(
        "run.start",
        &serde_json::json!({ "device": target.id(), "mode": mode, "hot_reload": hot_reload && !release }),
    );

    if let Target::IosSimulator(udid) = &target {
        return super::ios::run(udid, release, profile.as_deref());
    }

    // The overlay is the agent's, which a build keeps only with debug assertions: `dev`'s.
    let build_overlay =
        build_overlay && !release && profile.as_deref().is_none_or(|profile| profile == "dev");
    let result = run_session(
        project,
        &target,
        hot_reload && !release,
        release,
        profile,
        verbose,
        SessionExtras {
            web,
            agent,
            run_endpoint,
            build_overlay,
            register_associations,
        },
    );
    // `run.stop` closes `run.start` on every outcome; the `error` event that
    // follows a failure carries the exit code.
    ui::emit(
        "run.stop",
        &serde_json::json!({ "interrupted": matches!(result, Err(CliError::Interrupted)) }),
    );
    result?;
    ui::outro(style("Application finished").green())?;
    Ok(())
}

/// The `flui run` flags that only some targets read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RunOptions {
    /// The browser target's server.
    pub(crate) web: WebOptions,
    /// `--agent`: serve the app to an AI agent.
    pub(crate) agent: bool,
    /// `--no-build-overlay` turns this off: a debug run on this desktop shows
    /// each rebuild over the running app's windows (`build.report`).
    pub(crate) build_overlay: bool,
    /// `--register-associations`: a development build on this desktop
    /// registers its URL schemes and file types with Windows as a release
    /// build does.
    pub(crate) register_associations: bool,
}

/// [`RunOptions`] once `--agent` has become a session.
struct SessionExtras {
    web: WebOptions,
    agent: Option<Session>,
    /// Where an agent asks this run for reloads, named in the session file (ADR-0401).
    run_endpoint: Option<RunEndpoint>,
    build_overlay: bool,
    register_associations: bool,
}

/// The part of `execute` whose outcome `run.stop` reports.
fn run_session(
    project: Project,
    target: &Target,
    hot_reload: bool,
    release: bool,
    profile: Option<String>,
    verbose: bool,
    extras: SessionExtras,
) -> CliResult<()> {
    let SessionExtras {
        web,
        agent,
        run_endpoint,
        build_overlay,
        register_associations,
    } = extras;
    if let Target::Android(device) = target {
        if matches!(project, Project::Worker(_)) {
            return Err(CliError::Unsupported {
                what: "running a worker hot-reload project on Android".into(),
                reason: "the host/worker split targets the desktop; use `flui run --scene` for Android scene reload".into(),
            });
        }
        let mut strategy = AndroidSession::new(device.clone(), release, hot_reload, agent)?;
        return dev_loop(&mut strategy, run_endpoint);
    }
    if let Target::Browser(browser) = target {
        if matches!(project, Project::Worker(_)) {
            return Err(CliError::Unsupported {
                what: "running a worker hot-reload project in a browser".into(),
                reason:
                    "the host/worker split targets the desktop; run the application project instead"
                        .into(),
            });
        }
        let mut strategy = BrowserSession::new(browser.clone(), release, hot_reload, web, agent)?;
        return dev_loop(&mut strategy, run_endpoint);
    }
    // The application runs on this desktop: refused before it is built when
    // it opens links or files a later launch could not hand to it.
    // An application's run names the binary it builds, selected once: a
    // hot-reload session keeps it. A worker project's hot reload builds its
    // host through its own strategy; a run without it (a release run among
    // them) runs the host as an application, in the run's mode.
    let build = match &project {
        Project::Application { selected } => {
            let root =
                std::env::current_dir().context("failed to resolve application directory")?;
            let host = crate::build::DesktopBuilder::detect_host_target(&root)?;
            let build = desktop_build(selected, release, agent.as_ref());
            require_one_instance(&root, &host, &selected.built_package(), &build.features)?;
            build
        }
        Project::Worker(project) if !hot_reload => {
            let selected = host_target(project)?;
            desktop_build(&selected, release, None)
        }
        Project::Worker(_) => DesktopBuild::default(),
    };
    if hot_reload {
        match project {
            Project::Worker(project) => {
                ui::success(format!(
                    "Worker hot reload: {} → {}",
                    style(&project.config.worker_package).cyan(),
                    style(&project.config.host_package).cyan()
                ))?;
                let floor_env =
                    crate::config::project_floors(&project.config_dir)?.host_cargo_env();
                let logic_root =
                    canonical_or_given(&project.config_dir.join(&project.config.logic_watch));
                let placer = placement::Placer::new(placement::Shapes::read(&logic_root));
                let host = host_target(&project)?;
                let host_binary = HostBinary {
                    package: host.package_id().clone(),
                    name: host.name().to_owned(),
                };
                // `--agent` refuses a worker project, so its host's agent serves only this run:
                // the overlay, and the outcome of each worker build, which the run reads with
                // or without the overlay (ADR-0393 §5).
                let (agent, build_report) = if build_overlay {
                    overlay_session(agent, build_overlay)?
                } else {
                    (Session::create_unlisted().ok(), None)
                };
                let mut strategy = WorkerHost {
                    project,
                    agent,
                    build_report,
                    outcomes: Outcomes::Unavailable,
                    profile,
                    verbose,
                    floor_env,
                    register_associations,
                    logic_root,
                    placer,
                    statics: statics::Warned::default(),
                    staging: None,
                    host: None,
                    running: None,
                    host_binary,
                    toolchain_libraries: std::cell::OnceCell::new(),
                };
                dev_loop(&mut strategy, None)?;
            }
            Project::Application { selected } => {
                // The desktops map images where ADR-0096 §2 holds (ADR-0394 §6); a development
                // dylib past a Windows DLL's export budget leaves the run on the static build
                // (ADR-0096 §4).
                let opt_in = std::env::var_os(image_session::UNMEASURED_IMAGES);
                let images = if image_session::builds_images(opt_in.as_deref()) {
                    let root = std::env::current_dir()
                        .context("failed to resolve application directory")?;
                    let host = crate::build::DesktopBuilder::detect_host_target(&root)?;
                    image_session::image_project(&selected, &host)?
                } else {
                    None
                };
                let (agent, build_report) = overlay_session(agent, build_overlay)?;
                if let Some((image_project, plan)) = images {
                    ui::success("Hot reload enabled (the library reloads as an image)")?;
                    let root = std::env::current_dir()
                        .context("failed to resolve application directory")?;
                    let floor_env = crate::config::project_floors(&root)?.host_cargo_env();
                    let mut strategy = image_session::ImageSession::new(
                        image_project,
                        plan,
                        build,
                        profile,
                        verbose,
                        agent,
                        build_report,
                        floor_env,
                        register_associations,
                    );
                    return dev_loop(&mut strategy, run_endpoint);
                }
                ui::success("Hot reload enabled (process restart)")?;
                let mut strategy = ProcessRestart {
                    build,
                    profile,
                    verbose,
                    agent,
                    build_report,
                    register_associations,
                    staging: None,
                    started: None,
                    toolchain_libraries: std::cell::OnceCell::new(),
                };
                dev_loop(&mut strategy, run_endpoint)?;
            }
        }
    } else {
        run_once(
            &build,
            release,
            profile,
            verbose,
            agent.as_ref(),
            register_associations,
        )?;
    }
    Ok(())
}

/// The session a hot-reload run starts its app with, and the reporter that shows its builds
/// over the app's windows (`build.report`, ADR-0395), unless `--no-build-overlay`.
///
/// The overlay reaches the app through its agent, so a run without `--agent` opens a session of
/// its own, unlisted: `flui mcp` keeps finding the session a `flui run --agent` wrote. A run that
/// cannot open one runs without the overlay.
fn overlay_session(
    agent: Option<Session>,
    build_overlay: bool,
) -> CliResult<(Option<Session>, Option<BuildReporter>)> {
    Ok(match agent {
        Some(session) if build_overlay => {
            let reporter = start_build_reporter(&session)?;
            (Some(session), reporter)
        }
        None if build_overlay => match Session::create_unlisted() {
            Ok(session) => {
                let reporter = start_build_reporter(&session)?;
                (reporter.is_some().then_some(session), reporter)
            }
            Err(why) => {
                ui::warning(format!("rebuilds are not shown in the app: {why}"))?;
                (None, None)
            }
        },
        agent => (agent, None),
    })
}

/// The thread that shows the run's builds in the app `session` reaches (`build.report`), or
/// none, with a warning, when it cannot start: the run goes on without the overlay.
fn start_build_reporter(session: &Session) -> CliResult<Option<BuildReporter>> {
    match BuildReporter::start(session.credentials().clone()) {
        Ok(reporter) => Ok(Some(reporter)),
        Err(why) => {
            ui::warning(format!("rebuilds are not shown in the app: {why}"))?;
            Ok(None)
        }
    }
}

/// The run endpoint where `flui mcp` asks this run for reloads (`run.reload`, ADR-0401), named
/// as `run` in `session`'s file; none, with a warning, when it cannot start: the run goes on
/// without it.
fn serve_reloads(session: &mut Session) -> CliResult<Option<RunEndpoint>> {
    let endpoint = match RunEndpoint::start(session.credentials().token.clone()) {
        Ok(endpoint) => endpoint,
        Err(why) => {
            ui::warning(format!("an agent cannot ask this run for reloads: {why}"))?;
            return Ok(None);
        }
    };
    if let Err(why) = session.name_run(endpoint.address()) {
        ui::warning(format!("an agent cannot ask this run for reloads: {why}"))?;
        return Ok(None);
    }
    Ok(Some(endpoint))
}

/// What `--agent` needs before anything is built: this desktop, an Android
/// device or a browser with a remote protocol of its own, and an application.
/// Then the session (endpoint, token, session file) it will launch the app
/// with; an Android app's endpoint is an abstract socket that `adb forward`
/// carries a loopback port to, a page's app's a global this command reaches
/// through the browser. A debug build serves the agent as it is; a profile
/// without debug assertions builds with the `driver` feature. A run that `serves_reloads` names its
/// run endpoint in the file before `run.agent.ready` reports it.
fn start_agent_session(
    project: &Project,
    target: &Target,
    release: bool,
    profile: Option<&str>,
    serves_reloads: bool,
) -> CliResult<(Session, Option<RunEndpoint>)> {
    if let Target::Browser(browser) = target
        && Dialect::of(&browser.id).is_none()
    {
        return Err(CliError::Unsupported {
            what: format!("`flui run --agent` in {}", browser.name),
            reason: "it has no remote protocol of its own (WebDriver BiDi or the DevTools \
                     protocol) to reach the page through; run it in Firefox, Chrome, Chromium \
                     or Edge (docs/gaps.md#the-driver-agent-cannot-reach-a-page-in-safari)"
                .into(),
        });
    }
    if let Target::IosSimulator(_) = target {
        return Err(CliError::Unsupported {
            what: format!("`flui run --agent` on {}", target.label()),
            reason: "the iOS run launches the app once through `simctl` and carries no agent \
                     endpoint to it; run it on this desktop, an Android device or a browser \
                     (docs/gaps.md#the-driver-agent-cannot-reach-an-app-in-the-ios-simulator)"
                .into(),
        });
    }
    let selected = match project {
        Project::Worker(_) => {
            return Err(CliError::Unsupported {
                what: "`flui run --agent` on a worker hot-reload project".into(),
                reason: "run the application project instead".into(),
            });
        }
        Project::Application { selected } => selected,
    };
    // Cargo's `dev` profile is the one known to keep debug assertions; any
    // other may drop them, and the feature costs nothing where they stay.
    let optimized = release || profile.is_some_and(|profile| profile != "dev");
    let driver_feature = if optimized {
        let Some(feature) = selected.framework().feature(agent::DRIVER_FEATURE) else {
            return Err(CliError::Unsupported {
                what: "`flui run --agent` on an optimized build of this package".into(),
                reason: "it names neither `flui` nor `flui-app`, whose `driver` feature keeps \
                         the agent in a build without debug assertions; run a debug build"
                    .into(),
            });
        };
        Some(feature)
    } else {
        None
    };
    let start = std::env::current_dir().context("could not read current directory")?;
    let workspace = find_workspace_root(&start);
    let target_dir = agent::target_dir_override();
    let mut session = match target {
        Target::Android(device) => Session::create_forwarded(
            &start,
            workspace.as_deref(),
            target_dir.as_deref(),
            &find_adb()?,
            &device.serial,
        )?,
        Target::Browser(_) => Session::create_relayed(
            &start,
            workspace.as_deref(),
            target_dir.as_deref(),
            browser::PAGE_EXPORT,
        )?,
        _ => Session::create(&start, workspace.as_deref(), target_dir.as_deref())?,
    };
    if let Some(feature) = driver_feature {
        session = session.with_driver_feature(feature);
    }
    let file = session
        .file()
        .expect("BUG: every session `--agent` opens is listed")
        .to_owned();
    ui::success(format!(
        "Agent session: {} (connect with `flui mcp`)",
        style(file.display()).cyan()
    ))?;
    let mut ready = serde_json::json!({
        "endpoint": session.app_endpoint(),
        "session": file,
    });
    match (&session.credentials().endpoint, target) {
        (agent::Endpoint::Forwarded(address), _) => {
            ready["forwarded"] = serde_json::json!(address);
        }
        (agent::Endpoint::Local(address), Target::Browser(_)) => {
            ready["relayed"] = serde_json::json!(address);
        }
        (agent::Endpoint::Local(_), _) => {}
    }
    let run_endpoint = if serves_reloads {
        serve_reloads(&mut session)?
    } else {
        None
    };
    if let Some(run) = &run_endpoint {
        ready["run"] = serde_json::json!(run.address());
    }
    ui::emit("run.agent.ready", &ready);
    Ok((session, run_endpoint))
}

/// What a desktop run's cargo commands build. The commands that build and
/// run the application and the check of what it declares read this one
/// value, so the check reads what is built.
#[derive(Debug, Default)]
pub(super) struct DesktopBuild {
    /// The `--package` and `--bin` of the application's binary
    /// ([`run_selection`]); empty for cargo's own choice.
    selection: Vec<String>,
    /// The features the run's mode turns on beyond the package's defaults
    /// ([`FrameworkDependency::mode_features`](crate::build::framework::FrameworkDependency::mode_features)):
    /// the agent's driver, or a release run's ceiling.
    features: Vec<String>,
}

/// What a desktop run of `selected` builds, `release` or not, for `agent`.
/// `release` is the run's mode, which `execute` reads once
/// ([`Profile::of_run`](crate::build::Profile::of_run)).
fn desktop_build(
    selected: &crate::build::util::cargo::CargoTarget,
    release: bool,
    agent: Option<&Session>,
) -> DesktopBuild {
    let mode = if release {
        crate::build::Profile::Release
    } else {
        crate::build::Profile::Debug
    };
    DesktopBuild {
        selection: selected.cargo_args(),
        features: selected
            .framework()
            .mode_features(mode, agent.and_then(Session::driver_feature)),
    }
}

/// Adds what the run builds to a `cargo` command: the binary and features
/// of `build` and the agent's credentials.
fn with_build(cmd: &mut Command, build: &DesktopBuild, agent: Option<&Session>) {
    cmd.args(&build.selection);
    for feature in &build.features {
        cmd.args(["--features", feature]);
    }
    if let Some(session) = agent {
        session.apply(cmd);
    }
}

/// The binary a desktop run of the application at `root` builds and runs:
/// the one plain `cargo run` would choose, as `flui build` selects it. The
/// run names it to cargo (`--package`, `--bin`), so the build the
/// one-instance check reads and the build that runs are one selection:
/// plain `cargo run` among several default members would turn on the
/// features every member asks of a shared dependency.
fn run_selection(
    root: &Path,
) -> crate::build::error::BuildResult<crate::build::util::cargo::CargoTarget> {
    select_unit(root, &crate::build::BuildUnit::DefaultBinary)
}

/// The binary `cargo run -p <host_package>` of a worker project would start.
fn host_target(
    project: &WorkerHotReloadProject,
) -> CliResult<crate::build::util::cargo::CargoTarget> {
    let unit = crate::build::BuildUnit::Package(project.config.host_package.clone());
    select_unit(&project.workspace_root, &unit).map_err(|error| CliError::NotFluiProject {
        reason: format!("`[hot_reload] host_package` names no binary of the workspace: {error}"),
    })
}

/// The binary of `unit` in the workspace at `root`, as `flui build` selects it.
fn select_unit(
    root: &Path,
    unit: &crate::build::BuildUnit,
) -> crate::build::error::BuildResult<crate::build::util::cargo::CargoTarget> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::build::error::BuildError::Other(format!(
                "could not start the target selection runtime: {error}"
            ))
        })?
        .block_on(crate::build::util::cargo::select_target(root, unit))
}

/// Refuse a desktop run for `host` of `package`, the application at `root`
/// the run builds ([`run_selection`]), that opens links or files without the
/// code that keeps one instance of it, read with the run's `features`
/// ([`DesktopBuild::features`]).
fn require_one_instance(
    root: &Path,
    host: &str,
    package: &crate::build::BuiltPackage,
    features: &[String],
) -> CliResult<()> {
    crate::declarations::Declarations::collect(
        crate::declarations::Build::at(root)
            .selecting(crate::declarations::Selection::of_built(Some(package)))
            .features(features),
        &[host],
    )?
    .require_one_instance(host)?;
    Ok(())
}

/// Ask the application `cmd` starts to register its URL schemes with
/// Windows (`--register-associations`), as a release build does by itself.
fn with_registration(cmd: &mut Command, register_associations: bool) {
    if register_associations {
        cmd.env(env::REGISTER_ASSOCIATIONS, "1");
    }
}

/// Point the application `cmd` starts at the project's own files for its
/// assets (ADR-0384 §4): the project's root, which the keys `[assets]
/// directories` declares are relative to, as an absolute path, so an edited
/// asset is read on its next load without a copy. Outside a project nothing
/// is set, and the application reads its package.
fn with_asset_root(cmd: &mut Command, root: &Path) {
    let Ok(root) = std::path::absolute(root) else {
        return;
    };
    if let Some(project) = crate::config::nearest_project_dir(&root) {
        cmd.env(env::ASSET_ROOT, project);
    }
}

// ============================================================================
// Target device resolution
// ============================================================================

/// Where `flui run` launches the application.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Target {
    /// This machine.
    Host,
    /// An iOS simulator, by exact UDID.
    IosSimulator(String),
    /// An installed browser, opened on the dev server's URL.
    Browser(Browser),
    /// An Android device or emulator `adb` sees as online, by serial.
    Android(AndroidDevice),
}

/// An online Android device from `flui devices`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AndroidDevice {
    serial: String,
    name: String,
}

/// A browser `flui devices` found, with what launches it: a `.app` bundle
/// on macOS, the executable elsewhere.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Browser {
    id: String,
    name: String,
    launch: PathBuf,
}

impl Target {
    fn id(&self) -> String {
        match self {
            Self::Host => host_device_id(),
            Self::IosSimulator(udid) => udid.clone(),
            Self::Browser(browser) => browser.id.clone(),
            Self::Android(device) => device.serial.clone(),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Host => format!("{} (this machine)", host_device_id()),
            Self::IosSimulator(udid) => format!("iOS simulator {udid}"),
            Self::Browser(browser) => format!("{} (browser)", browser.name),
            Self::Android(device) => format!("{} (Android, {})", device.name, device.serial),
        }
    }
}

/// The host's own device id, as `flui devices` lists it.
fn host_device_id() -> String {
    std::env::consts::OS.to_string()
}

/// Device names that mean "this machine".
fn is_host_device(device: &str) -> bool {
    let lower = device.trim().to_ascii_lowercase();
    matches!(lower.as_str(), "desktop" | "host" | "this") || lower == std::env::consts::OS
}

/// Resolve `--device` against the same discovery `flui devices` performs.
///
/// Exact id, then exact name (case-insensitive), then a unique prefix of
/// either. A device that exists but cannot be driven by `flui run` yet (a
/// browser) is an `Unsupported` error naming the alternative — never a
/// silent fallback to another platform.
///
/// An Android device named by its serial is found before the other
/// platforms are probed: a browser's id is `browser:<name>`, so no browser
/// can take an exact serial, and probing the browsers starts each installed
/// one to read its version, up to a probe's timeout apiece. Otherwise the
/// list is the one `flui devices` prints, each platform probed once.
fn resolve_target(device: Option<&str>) -> CliResult<Target> {
    use super::devices::discover;
    use crate::DevicePlatform;

    let Some(query) = device.map(str::trim).filter(|q| !q.is_empty()) else {
        return Ok(Target::Host);
    };
    if is_host_device(query) {
        return Ok(Target::Host);
    }

    let android = discover(Some(DevicePlatform::Android), false).devices;
    if let Some(device) = android.iter().find(|device| device.id == query) {
        return match_target(device);
    }
    let mut devices = discover(Some(DevicePlatform::Desktop), false).devices;
    devices.extend(android);
    devices.extend(discover(Some(DevicePlatform::Ios), false).devices);
    devices.extend(discover(Some(DevicePlatform::Web), false).devices);
    match_target(select_device(&devices, query)?)
}

/// Pick one device for `query` out of `devices` (see [`resolve_target`]).
fn select_device<'d>(
    devices: &'d [super::devices::Device],
    query: &str,
) -> CliResult<&'d super::devices::Device> {
    let lower = query.to_ascii_lowercase();
    if let Some(device) = devices.iter().find(|d| d.id == query) {
        return Ok(device);
    }
    if let Some(device) = devices
        .iter()
        .find(|d| d.name.to_ascii_lowercase() == lower)
    {
        return Ok(device);
    }
    let candidates: Vec<&super::devices::Device> = devices
        .iter()
        .filter(|d| {
            d.id.to_ascii_lowercase().starts_with(&lower)
                || d.name.to_ascii_lowercase().starts_with(&lower)
        })
        .collect();
    match candidates.as_slice() {
        [device] => Ok(device),
        [] => Err(CliError::DeviceNotFound {
            name: query.to_string(),
            hint: "run `flui devices` to see ids and names".into(),
        }),
        many => Err(CliError::DeviceNotFound {
            name: query.to_string(),
            hint: format!(
                "ambiguous; candidates: {}",
                many.iter()
                    .map(|d| format!("{} ({})", d.name, d.id))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }),
    }
}

/// The device `flui run --scene` pushes its plugin to: the one `device`
/// names, as [`resolve_target`] finds it, which must be an Android device, or
/// else the one Android device `adb` sees online.
fn scene_device(device: Option<&str>) -> CliResult<AndroidDevice> {
    use super::devices::{Status, discover};
    use crate::DevicePlatform;

    if let Some(query) = device.map(str::trim).filter(|query| !query.is_empty()) {
        return match resolve_target(Some(query))? {
            Target::Android(device) => Ok(device),
            other => Err(CliError::Unsupported {
                what: other.label(),
                reason: "`flui run --scene` pushes its plugin to an Android device".into(),
            }),
        };
    }
    let devices = discover(Some(DevicePlatform::Android), false).devices;
    let online: Vec<&super::devices::Device> = devices
        .iter()
        .filter(|device| device.status == Status::Online)
        .collect();
    match online.as_slice() {
        [device] => Ok(AndroidDevice {
            serial: device.id.clone(),
            name: device.name.clone(),
        }),
        [] => Err(CliError::DeviceNotFound {
            name: "an online Android device".into(),
            hint: "connect one or boot an emulator; `flui devices` lists what adb sees".into(),
        }),
        many => Err(CliError::DeviceNotFound {
            name: "one Android device".into(),
            hint: format!(
                "{} are online ({}); name one with --device",
                many.len(),
                many.iter()
                    .map(|device| device.id.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }),
    }
}

fn match_target(device: &super::devices::Device) -> CliResult<Target> {
    use crate::DevicePlatform;
    match device.platform {
        DevicePlatform::Desktop => Ok(Target::Host),
        DevicePlatform::Ios => Ok(Target::IosSimulator(device.id.clone())),
        DevicePlatform::Android => {
            use crate::commands::devices::Status;
            match device.status {
                Status::Online => Ok(Target::Android(AndroidDevice {
                    serial: device.id.clone(),
                    name: device.name.clone(),
                })),
                Status::Unauthorized => Err(CliError::DeviceNotFound {
                    name: device.id.clone(),
                    hint: "the device has not authorized this computer; accept the USB debugging prompt on it".into(),
                }),
                status => Err(CliError::DeviceNotFound {
                    name: device.id.clone(),
                    hint: format!(
                        "adb reports it as {}; reconnect it or boot the emulator",
                        format!("{status:?}").to_ascii_lowercase()
                    ),
                }),
            }
        }
        DevicePlatform::Web => {
            let launch = device
                .details
                .get("path")
                .ok_or_else(|| CliError::Unsupported {
                    what: format!("running in {}", device.name),
                    reason: "`flui devices` found no launch path for this browser".into(),
                })?;
            Ok(Target::Browser(Browser {
                id: device.id.clone(),
                name: device.name.clone(),
                launch: PathBuf::from(launch),
            }))
        }
    }
}

// ============================================================================
// Run once
// ============================================================================

/// Run the app once without hot reload, and wait for it.
///
/// Goes through the same child policy as the dev loop, so `--json` gets the
/// `run.app.*` events and Ctrl-C stops the app before the CLI returns.
/// `build` names the binary to run and its features.
fn run_once(
    build: &DesktopBuild,
    release: bool,
    profile: Option<String>,
    verbose: bool,
    agent: Option<&Session>,
    register_associations: bool,
) -> CliResult<()> {
    let mut cmd = Command::new("cargo");
    cmd.arg("run");
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    cmd.envs(crate::config::project_floors(&root)?.host_cargo_env());
    if release {
        cmd.arg("--release");
    } else if let Some(prof) = profile {
        cmd.args(["--profile", &prof]);
    }
    if verbose {
        cmd.arg("--verbose");
    }
    with_build(&mut cmd, build, agent);
    with_registration(&mut cmd, register_associations);
    with_asset_root(&mut cmd, &root);

    ui::step("Building and running...")?;
    let interrupted = install_interrupt_flag();
    let mut child = spawn_child(cmd, "Failed to spawn application")?;
    announce_started(&child, "Application started");
    loop {
        // The flag first: on a terminal Ctrl-C reaches the whole foreground
        // group, so the app usually dies by signal *before* this loop sees
        // the flag — that is an interruption, not an application failure.
        if interrupted.swap(false, Ordering::SeqCst) {
            if stop_child(Some(&mut child)) {
                ui::emit("run.app.stop", &serde_json::json!({}));
            }
            return Err(CliError::Interrupted);
        }
        match child.try_wait() {
            Ok(Some(status)) => {
                child.drain_output();
                ui::emit(
                    "run.app.exit",
                    &serde_json::json!({ "code": status.code() }),
                );
                if status.success() {
                    return Ok(());
                }
                // A signal death right after Ctrl-C is the interruption.
                std::thread::sleep(Duration::from_millis(50));
                if status.code().is_none() && interrupted.swap(false, Ordering::SeqCst) {
                    return Err(CliError::Interrupted);
                }
                return Err(CliError::RunFailed {
                    details: describe_exit(status),
                });
            }
            Ok(None) => {}
            Err(e) => return Err(CliError::context(e, "Could not wait for the application")),
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// Environment variables the dev loop sets for the app it launches. They are
/// the contract with the runtime half of hot reload (`flui_hot_reload::env`,
/// read inside the app); the names are duplicated here
/// so the CLI does not link the framework, and `env_names_match_the_runtime`
/// below keeps the two in step.
mod env {
    /// Set to `1` when the app is launched by `flui run` with hot reload on.
    pub(crate) const HOT_RELOAD: &str = "FLUI_HOT_RELOAD";
    /// Path of the worker `cdylib` a `--hot-reload` host should load.
    pub(crate) const WORKER_PLUGIN: &str = "FLUI_WORKER_PLUGIN";
    /// Set to `1` by `flui run --register-associations`: a development build
    /// registers its URL schemes and file types with Windows. The application
    /// reads it in `flui-app` (`runner::associations::REGISTER_ENV`), which
    /// the CLI does not link.
    pub(crate) const REGISTER_ASSOCIATIONS: &str = "FLUI_REGISTER_ASSOCIATIONS";
    /// The project root a desktop run reads its assets from (ADR-0384 §4).
    /// The desktop host reads it in `flui-native` (`assets::DEVELOPMENT_ROOT_VAR`),
    /// which the CLI does not link.
    pub(crate) const ASSET_ROOT: &str = "FLUI_ASSET_ROOT";
}

// ============================================================================
// Development loop
// ============================================================================

/// What the loop can be told to do by a key press.
///
/// Only [`KeyReader`] constructs these, and it reads keys on Unix alone;
/// the loop still matches every variant so there is one dev loop, not two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(
    not(unix),
    allow(dead_code, reason = "only the Unix key reader constructs a key")
)]
enum HotKey {
    /// `r`: apply the cheapest reload the strategy offers.
    Reload,
    /// `R`: rebuild everything and start the app again from that build.
    Restart,
    /// `c`: clear the terminal.
    Clear,
    /// `h` / `?`: print the key legend.
    Help,
    /// `q`: stop the app and return.
    Quit,
}

impl HotKey {
    /// The key bound to each action; anything else is ignored.
    #[cfg(unix)]
    fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            b'r' => Some(Self::Reload),
            b'R' => Some(Self::Restart),
            b'c' => Some(Self::Clear),
            b'h' | b'?' => Some(Self::Help),
            b'q' => Some(Self::Quit),
            _ => None,
        }
    }
}

/// One thing the loop reacts to.
#[derive(Debug)]
enum LoopEvent {
    Changed(Vec<PathBuf>),
    Key(HotKey),
    /// A client of the run endpoint asked for a reload (`run.reload`).
    Asked(ReloadRequest),
    Interrupted,
    ChildExited(ExitStatus),
    /// The watcher channel closed; nothing more will arrive.
    WatcherClosed,
}

/// What a reload came to, and why a strategy that placed its edit applied it at its tier.
#[derive(Debug)]
struct Reload {
    outcome: Reloaded,
    /// Why the strategy placed the edit where it did; `None` for a strategy that places no
    /// edit, whose reason is what started the reload (`Cause::reason`).
    placed: Option<ReloadReason>,
}

impl From<Reloaded> for Reload {
    /// A reload whose reason is what started it.
    fn from(outcome: Reloaded) -> Self {
        Self {
            outcome,
            placed: None,
        }
    }
}

impl Reload {
    /// `outcome`, placed for `reason`, or for what started it when the placement names none.
    fn placed(outcome: Reloaded, reason: Option<ReloadReason>) -> Self {
        Self {
            outcome,
            placed: reason,
        }
    }
}

/// What started a reload.
enum Cause<'a> {
    /// A save of these paths.
    Saved(&'a [PathBuf]),
    /// The author's key or a client's call.
    Requested,
}

impl Cause<'_> {
    /// The reason of a reload no strategy placed: the first file saved, or the request.
    fn reason(&self) -> ReloadReason {
        match self {
            Self::Saved([first, ..]) => ReloadReason::Edited {
                file: reported_path(first),
            },
            Self::Saved([]) | Self::Requested => ReloadReason::Requested,
        }
    }
}

/// `path` as a reload's reason names it: relative to the directory the run runs in, with `/`
/// between its components, when it is under it, and as given otherwise.
fn reported_path(path: &Path) -> String {
    let canonical = canonical_or_given(path);
    let root = std::env::current_dir().map(|root| root.canonicalize().unwrap_or(root));
    match root.as_deref().map(|root| canonical.strip_prefix(root)) {
        Ok(Ok(relative)) => relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
        _ => path.display().to_string(),
    }
}

/// A hot-reload mode: how to build, spawn, and react to a change.
///
/// Strategies borrow the running app through `&mut Option<AppChild>` and never
/// take it by value: the loop keeps ownership, so an error anywhere inside a
/// strategy still leaves the child where the loop's cleanup can stop it.
///
/// Each step that builds answers what it came to, which the loop reports
/// (`run.reload`) and answers a client that asked for it with.
trait ReloadStrategy {
    /// Paths to watch (`recursive` flag per path).
    fn watch_paths(&self) -> Vec<(PathBuf, bool)>;
    /// Build everything and start the app into `child`. Leaves `None` when
    /// the build failed (the loop keeps watching so the user can fix and save).
    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload>;
    /// React to changed sources with the app possibly still running.
    fn on_change(&mut self, paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload>;
    /// The cheapest reload (`r`). Defaults to a change with no paths.
    fn reload(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        self.on_change(&[], child)
    }
    /// `R` and a client's process restart: build, then start the app again from that build. The
    /// default stops the app first; a strategy whose app runs from a staged copy builds first,
    /// so a build error leaves the app running (ADR-0393 §2).
    fn restart(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        stop_and_report(child);
        let reloaded = self.build_and_spawn(child)?;
        if matches!(reloaded.outcome, Reloaded::Failed(_)) {
            ui::warning("Build failed — fix errors and save to retry")?;
        }
        Ok(reloaded)
    }
    /// A client's restart in the process (ADR-0393 §4). The default is a process restart: only
    /// a strategy whose app restarts in its process has a lower tier to offer.
    fn restart_in_process(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        self.restart(child)
    }
    /// What `r` does, for the legend.
    fn reload_label(&self) -> &'static str;
    /// Whether the last build left something running. A process strategy
    /// answers from the child; a browser session has no child and answers
    /// from its own state.
    fn is_running(&self, child: Option<&AppChild>) -> bool {
        child.is_some()
    }
}

/// Drive `strategy` until `q`, Ctrl-C, or the watcher going away, applying
/// the reloads the clients of `endpoint` ask for too.
///
/// The child is always stopped on the way out — including when a step
/// returns an error — so a failed `flui run` never leaves an orphaned app.
/// The endpoint goes after it, answering what it still owes `shutting_down`.
fn dev_loop(strategy: &mut dyn ReloadStrategy, endpoint: Option<RunEndpoint>) -> CliResult<()> {
    let interrupted = install_interrupt_flag();
    let keys = KeyReader::start();

    ui::step("Building project...")?;
    let mut child = None;
    let result = strategy
        .build_and_spawn(&mut child)
        .and_then(|_| {
            if !strategy.is_running(child.as_ref()) {
                ui::warning(
                    "Build failed. Watching for changes... (fix errors and save to retry)",
                )?;
            }
            start_watcher(strategy.watch_paths())
        })
        .and_then(|watcher| {
            if keys.is_some() {
                print_key_legend(strategy)?;
            }
            let sources = Sources {
                interrupted,
                keys: keys.as_ref(),
                watcher: &watcher,
                endpoint: endpoint.as_ref(),
            };
            drive(strategy, &sources, &mut child)
        });

    // Cleanup runs for every outcome above, then the terminal is restored
    // (the key reader drops here) before anything else is printed.
    stop_and_report(&mut child);
    drop(keys);
    drop(endpoint);
    result
}

/// What the loop waits on.
struct Sources<'a> {
    interrupted: &'a AtomicBool,
    keys: Option<&'a KeyReader>,
    watcher: &'a SourceWatcher,
    endpoint: Option<&'a RunEndpoint>,
}

fn drive(
    strategy: &mut dyn ReloadStrategy,
    sources: &Sources<'_>,
    child: &mut Option<AppChild>,
) -> CliResult<()> {
    loop {
        let event = next_event(sources, child.as_mut());
        // A reload's time starts once the loop has what started it, not while it waited for one.
        let started = Instant::now();
        match event {
            LoopEvent::Interrupted => {
                ui::info("Interrupted, stopping...")?;
                return Err(CliError::Interrupted);
            }
            LoopEvent::Key(HotKey::Quit) => {
                ui::info("Stopping...")?;
                return Ok(());
            }
            LoopEvent::WatcherClosed => return Ok(()),
            LoopEvent::ChildExited(status) => {
                if let Some(exited) = child.as_mut() {
                    report_exit(exited, status);
                }
                *child = None;
                ui::info("Watching for changes to restart...")?;
            }
            LoopEvent::Changed(paths) => {
                log_changed_paths(&paths);
                ui::emit("run.change", &serde_json::json!({ "paths": paths }));
                report_reload(
                    strategy.on_change(&paths, child)?,
                    &Cause::Saved(&paths),
                    started,
                );
            }
            LoopEvent::Key(HotKey::Reload) => {
                ui::step(format!("{} (r)", strategy.reload_label()))?;
                report_reload(strategy.reload(child)?, &Cause::Requested, started);
            }
            LoopEvent::Key(HotKey::Restart) => {
                ui::step("Restarting (R)...")?;
                report_reload(strategy.restart(child)?, &Cause::Requested, started);
            }
            LoopEvent::Asked(request) => {
                let reloaded = match request.at_least() {
                    None | Some(ReloadTier::Reassemble) => {
                        ui::step(format!("{} (asked by a client)", strategy.reload_label()))?;
                        strategy.reload(child)?
                    }
                    Some(ReloadTier::Restart) => {
                        ui::step("Restarting (asked by a client)...")?;
                        strategy.restart_in_process(child)?
                    }
                    Some(_) => {
                        ui::step("Restarting (asked by a client)...")?;
                        strategy.restart(child)?
                    }
                };
                request.answer(&report_reload(reloaded, &Cause::Requested, started));
            }
            LoopEvent::Key(HotKey::Clear) => {
                let _ = console::Term::stderr().clear_screen();
            }
            LoopEvent::Key(HotKey::Help) => print_key_legend(strategy)?,
        }
    }
}

/// Reports what a reload `started` at came to (`run.reload`), and prints its outcome, reason and
/// time (ADR-0393 §5): the report a client that asked for the reload is answered with.
fn report_reload(reload: Reload, cause: &Cause<'_>, started: Instant) -> ReloadReport {
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let reason = reload.placed.unwrap_or_else(|| cause.reason());
    let what = match &reload.outcome {
        Reloaded::Applied { tier, .. } => match tier {
            ReloadTier::Reassemble => "Reassembled",
            ReloadTier::Restart => "Restarted",
            ReloadTier::ProcessRestart => "Process restarted",
            _ => "Applied",
        },
        Reloaded::Unchanged => "Unchanged",
        Reloaded::Failed(_) => "Build failed",
        _ => "Reloaded",
    };
    #[expect(
        clippy::cast_precision_loss,
        reason = "a reload's milliseconds are printed to a tenth of a second"
    )]
    let seconds = elapsed_ms as f64 / 1000.0;
    let _ = ui::info(format!(
        "{what} in {seconds:.1}s: {}",
        describe_reason(&reason)
    ));
    if let Reloaded::Applied { behind, .. } = &reload.outcome
        && let Some(warning) = describe_behind(behind)
    {
        let _ = ui::warning(warning);
    }
    if let Reloaded::Applied { kept, .. } = &reload.outcome
        && let Some(warning) = describe_kept(kept)
    {
        let _ = ui::warning(warning);
    }
    let report = ReloadReport::new(reload.outcome, elapsed_ms).reason(reason);
    ui::emit("run.reload", &report);
    report
}

/// Poll every source once, in priority order, waiting on the watcher for at
/// most 100 ms so key presses, Ctrl-C and a client's reload are picked up
/// promptly.
fn next_event(sources: &Sources<'_>, mut child: Option<&mut AppChild>) -> LoopEvent {
    loop {
        if sources.interrupted.swap(false, Ordering::SeqCst) {
            return LoopEvent::Interrupted;
        }
        if let Some(key) = sources.keys.and_then(KeyReader::try_recv) {
            return LoopEvent::Key(key);
        }
        if let Some(request) = sources.endpoint.and_then(RunEndpoint::next_request) {
            return LoopEvent::Asked(request);
        }
        if let Some(child) = child.as_deref_mut() {
            match child.try_wait() {
                Ok(Some(status)) => return LoopEvent::ChildExited(status),
                Ok(None) => {}
                Err(error) => {
                    let _ = ui::warning(format!("could not poll the application: {error}"));
                }
            }
        }
        match sources.watcher.recv_timeout(Duration::from_millis(100)) {
            Ok(paths) => return LoopEvent::Changed(paths),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return LoopEvent::WatcherClosed,
        }
    }
}

/// Watch `paths` and report them (`run.watch {paths}`): a save made after
/// that event is a change the loop sees.
fn start_watcher(paths: Vec<(PathBuf, bool)>) -> CliResult<SourceWatcher> {
    let mut watcher = SourceWatcher::try_new()
        .map_err(|e| CliError::context(e, "Failed to create file watcher"))?;
    let mut watched = Vec::new();
    for (path, recursive) in paths {
        if !path.exists() {
            ui::debug(format!(
                "not watching {}: it does not exist",
                path.display()
            ));
            continue;
        }
        watcher
            .watch(&path, recursive)
            .map_err(|e| CliError::context(e, format!("failed to watch {}", path.display())))?;
        ui::info(format!("Watching {}", style(path.display()).dim()))?;
        watched.push(path);
    }
    ui::emit("run.watch", &serde_json::json!({ "paths": watched }));
    Ok(watcher)
}

fn print_key_legend(strategy: &dyn ReloadStrategy) -> CliResult<()> {
    ui::note(
        "Keys",
        format!(
            "{}  {}\n{}  restart (rebuild all, then start again)\n{}  clear screen\n{}  this help\n{}  quit (Ctrl-C also stops the app)",
            style("r").bold(),
            strategy.reload_label().to_ascii_lowercase(),
            style("R").bold(),
            style("c").bold(),
            style("h").bold(),
            style("q").bold(),
        ),
    )?;
    Ok(())
}

/// The process-wide "Ctrl-C was pressed" flag.
static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl-C sets [`INTERRUPTED`] instead of killing the CLI outright: the app
/// must be stopped and reported first, or a recording ended. The listener is
/// installed once per process; a later caller reuses it.
pub(crate) fn install_interrupt_flag() -> &'static AtomicBool {
    static INSTALL: Once = Once::new();
    INSTALL.call_once(|| {
        // A tiny current-thread runtime on its own thread hosts the async
        // signal listener; the loop itself stays synchronous.
        std::thread::Builder::new()
            .name("flui-ctrl-c".into())
            .spawn(|| {
                // `enable_all`, not `enable_io`: on Unix the signal driver
                // rides on the I/O driver, but on Windows `ctrl_c` uses the
                // console handler and tokio's `signal` feature does not even
                // expose `enable_io` there.
                let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                else {
                    let _ = crate::ui::warning(
                        "could not start the Ctrl-C listener; default handling applies".to_string(),
                    );
                    return;
                };
                runtime.block_on(async {
                    while tokio::signal::ctrl_c().await.is_ok() {
                        INTERRUPTED.store(true, Ordering::SeqCst);
                    }
                });
            })
            .ok();
    });
    &INTERRUPTED
}

// ============================================================================
// Hot-keys
// ============================================================================

/// Single-key input for the dev loop.
///
/// Owns the terminal mode for the whole session: canonical mode and echo are
/// switched off once at start and restored exactly once when the reader is
/// dropped, on every exit path. Signals (`ISIG`) stay enabled, so Ctrl-C is
/// still a real SIGINT — delivered to the CLI *and* the app in the same
/// process group — and the interrupt flag, not a key, reports it. Reads use
/// a 100 ms timeout (`VMIN=0`, `VTIME=1`) so the reader thread notices the
/// stop flag and can be joined before the mode is restored; a reader stuck
/// in a blocking read was how a previous version left the shell in raw mode.
///
/// Only Unix terminals are supported; elsewhere hot-keys are simply absent
/// and the legend is not printed.
struct KeyReader {
    rx: mpsc::Receiver<HotKey>,
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
    /// Held for its `Drop`: restores the terminal after the thread is joined.
    #[cfg(unix)]
    _mode: raw_mode::Guard,
}

impl KeyReader {
    /// Start reading keys, or `None` when the session is not interactive
    /// (CI, pipes, `--json`, `--non-interactive`) or the platform has no
    /// raw-mode support.
    fn start() -> Option<Self> {
        if !ui::is_interactive() {
            return None;
        }
        #[cfg(unix)]
        {
            let mode = raw_mode::Guard::enter().ok()?;
            let stop = Arc::new(AtomicBool::new(false));
            let (tx, rx) = mpsc::channel();
            let thread_stop = Arc::clone(&stop);
            let thread = std::thread::Builder::new()
                .name("flui-keys".into())
                .spawn(move || {
                    // A `None` is the read timeout: loop around and re-check
                    // the stop flag.
                    while !thread_stop.load(Ordering::SeqCst) {
                        if let Some(key) = raw_mode::read_byte().and_then(HotKey::from_byte)
                            && tx.send(key).is_err()
                        {
                            return;
                        }
                    }
                })
                .ok()?;
            Some(Self {
                rx,
                stop,
                thread: Some(thread),
                _mode: mode,
            })
        }
        #[cfg(not(unix))]
        {
            None
        }
    }

    fn try_recv(&self) -> Option<HotKey> {
        self.rx.try_recv().ok()
    }
}

impl Drop for KeyReader {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        // `self._mode` drops after this and restores the terminal.
    }
}

#[cfg(unix)]
mod raw_mode {
    //! Minimal terminal-mode handling for the hot-key reader (see
    //! [`super::KeyReader`]), through `rustix`'s safe termios wrappers.

    use rustix::termios::{LocalModes, OptionalActions, SpecialCodeIndex, Termios};
    use std::io;

    /// Restores the original terminal attributes on drop.
    pub(super) struct Guard {
        original: Termios,
    }

    impl Guard {
        /// Switch stdin to non-canonical, no-echo mode with 100 ms reads.
        pub(super) fn enter() -> io::Result<Self> {
            let stdin = io::stdin();
            let original = rustix::termios::tcgetattr(&stdin)?;
            let mut raw = original.clone();
            raw.local_modes &= !(LocalModes::ICANON | LocalModes::ECHO);
            raw.special_codes[SpecialCodeIndex::VMIN] = 0;
            raw.special_codes[SpecialCodeIndex::VTIME] = 1;
            rustix::termios::tcsetattr(&stdin, OptionalActions::Now, &raw)?;
            Ok(Self { original })
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = rustix::termios::tcsetattr(io::stdin(), OptionalActions::Now, &self.original);
        }
    }

    /// Read one byte from stdin, or `None` after the `VTIME` timeout.
    pub(super) fn read_byte() -> Option<u8> {
        let mut byte = [0u8; 1];
        match rustix::io::read(io::stdin(), &mut byte) {
            Ok(1) => Some(byte[0]),
            _ => None,
        }
    }
}

// ============================================================================
// Child processes
// ============================================================================

/// Stop the app if it is running and report it (`run.app.stop`), so every
/// `run.app.start` a consumer saw is closed by exactly one stop or exit.
///
/// An app that already exited on its own is reported as that exit
/// (`run.app.exit`), so its code and its last output lines are not lost.
fn stop_and_report(child: &mut Option<AppChild>) {
    if reap_exited(child) {
        return;
    }
    if stop_child(child.as_mut()) {
        ui::emit("run.app.stop", &serde_json::json!({}));
    }
    *child = None;
}

/// Report and clear the app if it has exited on its own since it was last
/// polled, as when it was closed while a rebuild ran beside it. Returns
/// whether it had.
fn reap_exited(child: &mut Option<AppChild>) -> bool {
    let Some(running) = child.as_mut() else {
        return false;
    };
    let Ok(Some(status)) = running.try_wait() else {
        return false;
    };
    report_exit(running, status);
    *child = None;
    true
}

/// Forward the exited app's last output, then its exit (`run.app.exit`).
fn report_exit(exited: &mut AppChild, status: ExitStatus) {
    exited.drain_output();
    ui::emit(
        "run.app.exit",
        &serde_json::json!({ "code": status.code() }),
    );
    let _ = ui::info(format!("Application exited ({}).", describe_exit(status)));
}

/// Kill and reap the app if it is still running (bounded wait).
/// Returns whether a running app was actually stopped.
fn stop_child(child: Option<&mut AppChild>) -> bool {
    let Some(child) = child else { return false };
    if let Ok(Some(_)) = child.try_wait() {
        return false;
    }
    if let Err(e) = child.kill() {
        crate::ui::debug(format!("could not kill child process: {e}"));
    }
    wait_with_timeout(child, Duration::from_secs(5));
    child.drain_output();
    true
}

fn describe_exit(status: ExitStatus) -> String {
    status.code().map_or_else(
        || "terminated by signal".to_string(),
        |code| format!("exit code {code}"),
    )
}

/// Wrap a build in `run.build.start` / `run.build.done` events and a timing line.
fn timed_build(build: impl FnOnce() -> bool) -> bool {
    ui::emit("run.build.start", &serde_json::json!({}));
    let started = Instant::now();
    let ok = build();
    let seconds = started.elapsed().as_secs_f64();
    ui::emit(
        "run.build.done",
        &serde_json::json!({ "ok": ok, "seconds": seconds }),
    );
    if ok {
        let _ = ui::success(format!("Built in {seconds:.1}s"));
    }
    ok
}

fn announce_started(child: &AppChild, what: &str) {
    ui::emit("run.app.start", &serde_json::json!({ "pid": child.id() }));
    let _ = ui::success(format!("{what} (PID {})", child.id()));
}

/// Spawn with the stdio policy the session needs.
///
/// - The app never shares the CLI's stdin: the key reader owns the terminal
///   (and in CI there is nothing to read).
/// - In `--json` mode both of the app's output streams are piped and
///   forwarded line by line as `run.app.log {stream, line}`, so the machine
///   stream on stdout stays one object per line and nothing the app says is
///   lost to a human-only channel. In human mode both are inherited.
fn spawn_child(mut cmd: Command, context: &str) -> CliResult<AppChild> {
    cmd.stdin(Stdio::null());
    if ui::is_json() {
        cmd.stdout(Stdio::piped());
        cmd.stderr(Stdio::piped());
    } else {
        cmd.stdout(Stdio::inherit());
        cmd.stderr(Stdio::inherit());
    }
    let mut process = cmd.spawn().context(context)?;
    let mut forwarders = Vec::new();
    if let Some(stdout) = process.stdout.take() {
        forwarders.extend(forward_app_stream("stdout", stdout));
    }
    if let Some(stderr) = process.stderr.take() {
        forwarders.extend(forward_app_stream("stderr", stderr));
    }
    Ok(AppChild {
        process,
        forwarders,
    })
}

/// How long [`AppChild::drain_output`] waits for the forwarders to reach the
/// end of the app's streams. A process the app left behind can hold a pipe
/// open forever; past this bound its remaining output is forwarded whenever
/// it arrives, after the exit event.
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// The app's process together with the threads forwarding its output.
///
/// The forwarders read pipes the OS keeps buffered after the process exits,
/// so a reap alone says nothing about whether its last lines were forwarded:
/// [`Self::drain_output`] is what orders them before `run.app.exit`.
struct AppChild {
    process: Child,
    forwarders: Vec<std::thread::JoinHandle<()>>,
}

impl AppChild {
    /// Wait, at most [`OUTPUT_DRAIN_TIMEOUT`], until every forwarder has
    /// emitted the last line of its stream. Call it after the process is
    /// reaped and before reporting that it exited.
    fn drain_output(&mut self) {
        drain_forwarders(&mut self.forwarders, OUTPUT_DRAIN_TIMEOUT);
    }
}

impl std::ops::Deref for AppChild {
    type Target = Child;

    fn deref(&self) -> &Child {
        &self.process
    }
}

impl std::ops::DerefMut for AppChild {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.process
    }
}

/// Join the forwarders that finish within `timeout`; the rest stay detached.
fn drain_forwarders(forwarders: &mut Vec<std::thread::JoinHandle<()>>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while forwarders.iter().any(|handle| !handle.is_finished()) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    for handle in std::mem::take(forwarders) {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

/// Forward one of the app's output streams as `run.app.log` events.
///
/// Returns the forwarding thread, which ends when the stream reaches its end.
fn forward_app_stream<R: std::io::Read + Send + 'static>(
    stream: &'static str,
    reader: R,
) -> Option<std::thread::JoinHandle<()>> {
    std::thread::Builder::new()
        .name(format!("flui-app-{stream}"))
        .spawn(move || {
            for line in std::io::BufReader::new(reader).lines() {
                match line {
                    Ok(line) => ui::emit(
                        "run.app.log",
                        &serde_json::json!({ "stream": stream, "line": line }),
                    ),
                    Err(_) => break,
                }
            }
        })
        .ok()
}

/// Wait for a child process to exit, with a timeout to prevent infinite blocking.
///
/// If the child does not exit within `timeout`, it is left running. The caller
/// should have already called `child.kill()` before invoking this.
fn wait_with_timeout(child: &mut Child, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => return,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = crate::ui::warning(format!(
                        "Child process (PID {}) did not exit within {:?}",
                        child.id(),
                        timeout
                    ));
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                crate::ui::debug(format!("Error waiting for child: {e}"));
                return;
            }
        }
    }
}

fn log_changed_paths(paths: &[PathBuf]) {
    for path in paths {
        let _ = ui::info(format!("Change detected: {}", style(path.display()).dim()));
    }
}

// ============================================================================
// Browser: build for wasm32, serve, reload the page
// ============================================================================

/// The `flui run` flags that only a browser target reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct WebOptions {
    /// Dev-server port; `0` lets the OS pick a free one.
    pub(crate) port: u16,
    /// Open the browser on the first successful build.
    pub(crate) open: bool,
    /// With `--agent`: start the browser without a window.
    pub(crate) headless: bool,
}

/// `flui run --device browser:…`: the web build served from its output
/// directory, the browser opened once, and every later build turning into
/// a page reload through [`DevServer::reload`]. No child process: the page
/// is the running app, so [`ReloadStrategy::is_running`] is "the last build
/// succeeded".
///
/// With `--agent` this command starts the browser itself, with its remote
/// protocol on, installs the page's launch object before the app runs, and
/// carries the session's endpoint to the page ([`DrivenBrowser`]).
struct BrowserSession {
    root: PathBuf,
    browser: Browser,
    release: bool,
    hot_reload: bool,
    options: WebOptions,
    /// Drives the async web builder; one runtime for the session.
    runtime: tokio::runtime::Runtime,
    server: Option<DevServer>,
    built: bool,
    /// `--agent`: the session whose endpoint is carried to the page. Dropped
    /// after the browser it drives.
    driving: Option<DrivenBrowser>,
    agent: Option<Session>,
    /// What the build states in its page, from `flui.toml`; its base path is
    /// the one the dev server serves under.
    page: WebPage,
}

/// The browser `--agent` started and the relay that carries the session's
/// endpoint to its page. The relay goes first, ending its page connections
/// while the browser is still there.
struct DrivenBrowser {
    relay: Relay,
    _browser: LaunchedBrowser,
}

impl BrowserSession {
    /// What the last build came to: a page reloaded with it, or a failure whose errors this run
    /// does not read for the browser target.
    fn reloaded(&self) -> Reloaded {
        if self.built {
            Reloaded::applied(ReloadTier::ProcessRestart)
        } else {
            Reloaded::Failed(Diagnostics::new())
        }
    }

    fn new(
        browser: Browser,
        release: bool,
        hot_reload: bool,
        options: WebOptions,
        agent: Option<Session>,
    ) -> CliResult<Self> {
        if agent.is_some() && !options.open {
            return Err(CliError::Unsupported {
                what: "`flui run --agent --no-open` in a browser".into(),
                reason: "the agent reaches the page through the browser this command starts".into(),
            });
        }
        let root = std::env::current_dir()?;
        let page = crate::config::web_page(crate::config::nearest_project(&root)?.as_ref());
        Ok(Self {
            root,
            browser,
            release,
            hot_reload,
            options,
            runtime: tokio::runtime::Runtime::new().context("start the build runtime")?,
            server: None,
            built: false,
            driving: None,
            agent,
            page,
        })
    }

    /// Starts the browser on `url` with its remote protocol on, the launch
    /// object installed before the app's module runs, and the session's
    /// endpoint carried to the page. A browser started before goes first.
    fn drive(&mut self, url: &str) -> CliResult<()> {
        let Some(session) = &self.agent else {
            return Ok(());
        };
        self.driving = None;
        let dialect = Dialect::of(&self.browser.id).ok_or_else(|| CliError::Unsupported {
            what: format!("`flui run --agent` in {}", self.browser.name),
            reason: "it has no remote protocol of its own (docs/gaps.md#the-driver-agent-cannot-reach-a-page-in-safari)".into(),
        })?;
        let executable = browser::launch::executable(&self.browser.launch)
            .with_context(|| format!("find the executable of {}", self.browser.name))?;
        let (launched, mut link) =
            LaunchedBrowser::start(&executable, dialect, self.options.headless)
                .map_err(|error| agent_start_error(&self.browser.name, error))?;
        link.open(&browser::preload(&session.page_launch()), url)
            .context("open the app in the browser")?;
        let agent::Endpoint::Local(endpoint) = &session.credentials().endpoint else {
            return Err(CliError::Unsupported {
                what: "a page's agent behind a forwarded endpoint".into(),
                reason: "a page's session serves a local endpoint".into(),
            });
        };
        session.clear_endpoint();
        let relay = Relay::start(link, endpoint, session.app_endpoint().to_owned())
            .context("serve the agent's endpoint")?;
        ui::info(format!(
            "Opened {url} in {} for the agent (connect with `flui mcp`)",
            self.browser.name
        ))?;
        ui::emit(
            "run.web.open",
            &serde_json::json!({ "browser": self.browser.id, "url": url, "agent": true }),
        );
        self.driving = Some(DrivenBrowser {
            relay,
            _browser: launched,
        });
        Ok(())
    }

    fn builder(&self) -> (WebBuilder, crate::build::BuilderContext) {
        let driver_feature = self
            .agent
            .as_ref()
            .and_then(Session::driver_feature)
            .map(str::to_owned);
        let ctx = BuilderContextBuilder::new(self.root.clone())
            .agent_driver(driver_feature)
            // The page and the dev server name the same base path.
            .platform(Platform::Web {
                page: self.page.clone(),
            })
            .profile(if self.release {
                Profile::Release
            } else {
                Profile::Debug
            })
            .build();
        (WebBuilder::new(&self.root), ctx)
    }

    /// Environment problems are errors that end the session (nothing a
    /// file save fixes); a compile failure is `false`, and the loop keeps
    /// watching.
    fn build(&self) -> CliResult<bool> {
        let (builder, ctx) = self.builder();
        builder.validate_environment().map_err(environment_error)?;
        std::fs::create_dir_all(&ctx.output_dir)?;
        let ok = timed_build(|| {
            let result = self
                .runtime
                .block_on(builder.build_rust(&ctx))
                .and_then(|artifacts| {
                    self.runtime
                        .block_on(builder.build_platform(&ctx, &artifacts))
                });
            match result {
                Ok(_) => true,
                Err(error) => {
                    let _ = ui::error(format!("web build failed: {error}"));
                    false
                }
            }
        });
        Ok(ok)
    }

    fn output_dir(&self) -> PathBuf {
        self.builder().1.output_dir
    }
}

/// Why `flui run --agent` could not start `browser`: one too old for the link is refused as
/// Safari is, as an unsupported target (exit 2); anything else failed starting it (exit 1).
fn agent_start_error(browser: &str, error: LaunchError) -> CliError {
    match error {
        LaunchError::Unsupported(reason) => CliError::Unsupported {
            what: format!("`flui run --agent` in {browser}"),
            reason,
        },
        error => CliError::context(error, format!("start {browser} for the agent")),
    }
}

/// A missing tool or target is the environment's fault, not the build's:
/// exit 3 with the install hint, like `flui doctor` would report it.
fn environment_error(error: crate::build::error::BuildError) -> CliError {
    use crate::build::error::BuildError;
    match error {
        BuildError::ToolNotFound { tool, install_hint } => CliError::ToolNotFound {
            tool,
            suggestion: format!("install with: {install_hint}"),
        },
        BuildError::TargetNotInstalled {
            target,
            toolchain,
            install_cmd,
        } => CliError::ToolNotFound {
            tool: format!("Rust target {target} in {toolchain}"),
            suggestion: format!(
                "install with: {install_cmd}, or build it from source with `[unstable] \
                 build-std` in .cargo/config.toml and the `rust-src` component"
            ),
        },
        error @ BuildError::BuildStdIgnored { .. } => CliError::ToolNotFound {
            tool: "a toolchain that builds the target".into(),
            suggestion: error.to_string(),
        },
        BuildError::AndroidPlatformMissing {
            needed, installed, ..
        } => CliError::ToolNotFound {
            tool: format!(
                "an Android platform at API {needed} or later (installed: {})",
                crate::build::error::platform_levels(&installed)
            ),
            suggestion: format!("install with: sdkmanager \"platforms;android-{needed}\""),
        },
        BuildError::EnvVarError { var, reason } => CliError::ToolNotFound {
            tool: var,
            suggestion: reason,
        },
        other => CliError::Build(other),
    }
}

impl ReloadStrategy for BrowserSession {
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        if !self.hot_reload {
            return Vec::new();
        }
        vec![
            (self.root.join("src"), true),
            (self.root.join("Cargo.toml"), false),
            (self.root.join("platforms").join("web"), true),
        ]
    }

    fn build_and_spawn(&mut self, _child: &mut Option<AppChild>) -> CliResult<Reload> {
        self.built = self.build()?;
        if !self.built {
            return Ok(Reload::from(self.reloaded()));
        }
        if let Some(server) = &self.server {
            server.reload();
            // The agent's browser was closed, or its tab: the build starts another.
            let gone = self.agent.is_some()
                && !self
                    .driving
                    .as_ref()
                    .is_some_and(|driven| driven.relay.is_serving());
            if gone {
                let url = server.url();
                self.drive(&url)?;
            }
            return Ok(Reload::from(self.reloaded()));
        }
        let server = DevServer::start(
            self.output_dir(),
            self.options.port,
            self.page.base_href.clone(),
        )
        .context("start the dev server")?;
        let url = server.url();
        ui::emit(
            "run.web.serve",
            &serde_json::json!({ "url": url, "dir": server.root() }),
        );
        ui::success(format!("Serving at {}", style(&url).cyan().underlined()))?;
        self.server = Some(server);
        if self.agent.is_some() {
            self.drive(&url)?;
        } else if self.options.open {
            open_browser(&self.browser, &url)?;
        } else {
            ui::info(format!("Open {url} in {}", self.browser.name))?;
        }
        Ok(Reload::from(self.reloaded()))
    }

    fn on_change(&mut self, _paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        ui::step("Rebuilding...")?;
        let reloaded = self.build_and_spawn(child)?;
        if !self.built {
            ui::warning("Build failed. Watching for changes... (fix errors and save to retry)")?;
        }
        Ok(reloaded)
    }

    fn reload_label(&self) -> &'static str {
        "Rebuild and reload the page"
    }

    fn is_running(&self, _child: Option<&AppChild>) -> bool {
        self.built
    }
}

/// The command that opens `url` in `browser`: `open -a <bundle>` on macOS,
/// the executable itself elsewhere. Detached from the CLI's stdio.
fn browser_launch_command(launch: &Path, url: &str) -> Command {
    let mut command = if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg("-a").arg(launch);
        command
    } else {
        Command::new(launch)
    };
    command
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Opening the browser is a convenience: when it fails the URL is printed
/// and the session goes on, because the server is up either way.
fn open_browser(browser: &Browser, url: &str) -> CliResult<()> {
    match browser_launch_command(&browser.launch, url).spawn() {
        Ok(_) => {
            ui::info(format!("Opened {} in {}", url, browser.name))?;
            ui::emit(
                "run.web.open",
                &serde_json::json!({ "browser": browser.id, "url": url }),
            );
        }
        Err(error) => {
            ui::warning(format!(
                "could not open {} ({error}); open {url} yourself",
                browser.name
            ))?;
        }
    }
    Ok(())
}

// ============================================================================
// Android: build the APK, install, start, follow logcat
// ============================================================================

/// `flui run --device <serial>`: the APK installed with `adb install -r`,
/// `FluiActivity` started, and `adb logcat --pid` of the app kept as
/// the loop's child, so its lines are the app's output and its exit means
/// the app died. A change rebuilds, reinstalls and restarts.
struct AndroidSession {
    root: PathBuf,
    device: AndroidDevice,
    release: bool,
    hot_reload: bool,
    adb: PathBuf,
    /// The application id `flui platform add android` wrote into the manifest.
    package: String,
    runtime: tokio::runtime::Runtime,
    /// `--agent`: the app is built (with the `driver` feature for a release
    /// build) and started with the session's endpoint and token as intent
    /// extras. Dropped after the app is stopped, removing the forward.
    agent: Option<Session>,
}

/// What Android launches: the Activity the generated manifest names.
const ANDROID_ACTIVITY: &str = crate::build::android_manifest::ACTIVITY;

/// The `adb` of the Android SDK this host has.
fn find_adb() -> CliResult<PathBuf> {
    super::devices::find_android_tool("adb", "platform-tools").ok_or_else(|| {
        CliError::ToolNotFound {
            tool: "adb".into(),
            suggestion:
                "install Android SDK platform-tools and put `adb` on PATH, or set ANDROID_HOME"
                    .into(),
        }
    })
}

/// How long a stop of the app may take: `adb shell am force-stop` answers in
/// well under a second on a reachable device.
const FORCE_STOP_TIMEOUT: Duration = Duration::from_secs(10);

/// Stop `package` through `adb` (a command already aimed at the device), and
/// give up at `timeout`. The stop runs before every start and when the session
/// ends (`q`, Ctrl-C), so an `adb` that never answers (a hung server, a device
/// gone mid-call) costs the bound, never the CLI.
fn force_stop(mut adb: Command, package: &str, timeout: Duration) {
    let _ =
        crate::proc::output_with_timeout(adb.args(["shell", "am", "force-stop", package]), timeout);
}

impl AndroidSession {
    fn new(
        device: AndroidDevice,
        release: bool,
        hot_reload: bool,
        agent: Option<Session>,
    ) -> CliResult<Self> {
        let root = std::env::current_dir()?;
        let adb = find_adb()?;
        let config = FluiConfig::load_from(&root.join("flui.toml"))
            .context("flui.toml names the Android package (`[app] id`)")?;
        Ok(Self {
            root,
            device,
            release,
            hot_reload,
            adb,
            package: config.app.id.android_package().to_owned(),
            runtime: tokio::runtime::Runtime::new().context("start the build runtime")?,
            agent,
        })
    }

    fn adb(&self) -> Command {
        let mut command = Command::new(&self.adb);
        command.arg("-s").arg(&self.device.serial);
        command
    }

    /// Run one bounded `adb` command that must succeed.
    fn adb_ok(&self, args: &[&str], timeout: Duration) -> CliResult<std::process::Output> {
        let mut rendered = format!("adb -s {} {}", self.device.serial, args.join(" "));
        // The agent's launch token never reaches the output or the event stream.
        if let Some(session) = &self.agent {
            rendered = rendered.replace(&session.credentials().token, "<token>");
        }
        let output = crate::proc::output_with_timeout(self.adb().args(args), timeout)
            .with_context(|| rendered.clone())?;
        if output.status.success() {
            Ok(output)
        } else {
            ui::error(format!(
                "{rendered}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))?;
            Err(CliError::CommandFailed {
                context: rendered,
                exit_code: output.status.code(),
            })
        }
    }

    /// Environment problems end the session; a compile failure returns
    /// `None` and the loop keeps watching.
    fn build(&self) -> CliResult<Option<PathBuf>> {
        use crate::build::AndroidBuilder;
        let native_abis = self.adb_ok(
            &["shell", "getprop", "ro.product.cpu.abilist"],
            Duration::from_secs(10),
        )?;
        let native_abis = String::from_utf8_lossy(&native_abis.stdout);
        let abi = native_abis
            .trim()
            .split(',')
            .map(str::trim)
            .find(|abi| matches!(*abi, "arm64-v8a" | "armeabi-v7a" | "x86_64" | "x86"))
            .ok_or_else(|| CliError::Unsupported {
                what: format!("Android device {}", self.device.serial),
                reason: format!("no supported native ABI in {native_abis:?}"),
            })?;
        ui::debug(format!(
            "Android device {}: building native ABI {abi}",
            self.device.serial
        ));
        let builder = AndroidBuilder::new(&self.root).map_err(environment_error)?;
        builder
            .validate_environment(
                abi,
                if self.release {
                    Profile::Release
                } else {
                    Profile::Debug
                },
            )
            .map_err(environment_error)?;
        let floors = crate::config::project_floors(&self.root)?;
        let driver_feature = self
            .agent
            .as_ref()
            .and_then(Session::driver_feature)
            .map(str::to_owned);
        let ctx = BuilderContextBuilder::new(self.root.clone())
            .floors(floors)
            .agent_driver(driver_feature)
            .platform(Platform::Android {
                targets: vec![abi.to_owned()],
            })
            .profile(if self.release {
                Profile::Release
            } else {
                Profile::Debug
            })
            .build();
        std::fs::create_dir_all(&ctx.output_dir)?;
        let mut apk = None;
        timed_build(|| {
            let result = self
                .runtime
                .block_on(builder.build_rust(&ctx))
                .and_then(|artifacts| {
                    self.runtime
                        .block_on(builder.build_platform(&ctx, &artifacts))
                });
            match result {
                Ok(delivered) => {
                    apk = Some(delivered.apk.app_binary);
                    true
                }
                Err(error) => {
                    let _ = ui::error(format!("android build failed: {error}"));
                    false
                }
            }
        });
        Ok(apk)
    }

    fn install_and_start(&self, apk: &Path) -> CliResult<AppChild> {
        ui::step(format!("Installing on {}...", self.device.name))?;
        self.adb_ok(
            &["install", "-r", &apk.display().to_string()],
            Duration::from_secs(300),
        )?;
        ui::emit(
            "run.android.install",
            &serde_json::json!({ "serial": self.device.serial, "apk": apk }),
        );
        // A previous instance would keep the old library mapped.
        force_stop(self.adb(), &self.package, FORCE_STOP_TIMEOUT);
        let component = format!("{}/{ANDROID_ACTIVITY}", self.package);
        let mut start = vec!["shell", "am", "start", "-W", "-n", &component];
        if let Some(session) = &self.agent {
            start.extend(session.intent_extras());
        }
        self.adb_ok(&start, Duration::from_secs(60))?;
        let pid = self.wait_for_pid()?;
        ui::emit(
            "run.android.start",
            &serde_json::json!({ "package": self.package, "pid": pid }),
        );
        let mut logcat = self.adb();
        logcat.args(["logcat", "--pid", &pid, "-v", "brief"]);
        let child = spawn_child(logcat, "attach logcat")?;
        announce_started(&child, &format!("{} started (pid {pid})", self.package));
        Ok(child)
    }

    /// `am start -W` returns before the process is always visible to
    /// `pidof`; a few retries cover it.
    fn wait_for_pid(&self) -> CliResult<String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(output) = crate::proc::output_with_timeout(
                self.adb().args(["shell", "pidof", &self.package]),
                Duration::from_secs(10),
            ) && output.status.success()
            {
                let pid = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !pid.is_empty() {
                    return Ok(pid);
                }
            }
            if Instant::now() >= deadline {
                return Err(CliError::RunFailed {
                    details: format!(
                        "{} did not start on {} (no process after 10 s); `adb logcat` shows why",
                        self.package, self.device.serial
                    ),
                });
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

impl Drop for AndroidSession {
    /// `q` and Ctrl-C stop the app, like the desktop session stops its child.
    fn drop(&mut self) {
        force_stop(self.adb(), &self.package, FORCE_STOP_TIMEOUT);
    }
}

impl ReloadStrategy for AndroidSession {
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        if !self.hot_reload {
            return Vec::new();
        }
        vec![
            (self.root.join("src"), true),
            (self.root.join("Cargo.toml"), false),
            (self.root.join("platforms").join("android"), true),
        ]
    }

    /// A build that failed reports no errors: this run does not read cargo's messages for the
    /// Android target.
    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        let Some(apk) = self.build()? else {
            if !self.hot_reload {
                return Err(CliError::BuildFailed {
                    platform: "Android".into(),
                    details: "native compilation or APK packaging failed".into(),
                });
            }
            return Ok(Reload::from(Reloaded::Failed(Diagnostics::new())));
        };
        *child = Some(self.install_and_start(&apk)?);
        Ok(Reload::from(Reloaded::applied(ReloadTier::ProcessRestart)))
    }

    fn on_change(&mut self, _paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        stop_and_report(child);
        ui::step("Rebuilding...")?;
        let reloaded = self.build_and_spawn(child)?;
        if child.is_none() {
            ui::warning("Build failed. Watching for changes... (fix errors and save to retry)")?;
        }
        Ok(reloaded)
    }

    fn reload_label(&self) -> &'static str {
        "Rebuild, reinstall and restart"
    }
}

// ============================================================================
// Strategy: worker host (state-preserving hot reload)
// ============================================================================

/// Resolved host/worker project paths for `flui run`.
struct WorkerHotReloadProject {
    config: HotReloadConfig,
    /// Directory containing `flui.toml`.
    config_dir: PathBuf,
    /// Cargo workspace root (`target/` lives here).
    workspace_root: PathBuf,
}

/// Keep the host alive, rebuild the worker `cdylib` on save.
struct WorkerHost {
    project: WorkerHotReloadProject,
    /// The session the host is started with (its endpoint and token), unlisted: the build
    /// overlay reaches the host through its agent. `None` with `--no-build-overlay`, or when it
    /// could not open.
    agent: Option<Session>,
    /// Shows each rebuild over the running host's windows (`build.report`), connected to its
    /// agent as an observer. `None` without a session, or when it could not start.
    build_report: Option<BuildReporter>,
    /// What the running host did with each worker build, from its agent.
    outcomes: Outcomes,
    profile: Option<String>,
    verbose: bool,
    /// The application's floors (ADR-0244 §10), for the build and for the host it starts, as
    /// `cargo run` passed them on.
    floor_env: Vec<(&'static str, String)>,
    /// `--register-associations`: the host registers its URL schemes and file
    /// types with Windows.
    register_associations: bool,
    /// The worker crate's source directory, canonical: the reloadable crate
    /// whose edits are placed by their shape.
    logic_root: PathBuf,
    /// Places each edit and mints the version of each staged build.
    placer: placement::Placer,
    /// The worker crate's statics the run has warned of (ADR-0394 §5).
    statics: statics::Warned,
    /// This run's staging directory, which the first build opens.
    staging: Option<staged::Staging>,
    /// The host the last build that succeeded wrote, staged.
    host: Option<HostBuild>,
    /// The copy the host started last runs from, which a build keeps while that host may run.
    running: Option<staged::StagedExecutable>,
    /// The host's binary, which `cargo run -p <host_package>` would start.
    host_binary: HostBinary,
    /// Where the toolchain keeps the target's own dynamic libraries, read once.
    toolchain_libraries: std::cell::OnceCell<Option<PathBuf>>,
}

/// Whether `flui run` hears what the running host did with each worker build (ADR-0393 §5).
enum Outcomes {
    /// The running host's `reload` events, from its start.
    Watching(OutcomeWatch),
    /// No host runs yet, the run has no session, or the host's agent did not answer: its builds
    /// are taken as handed.
    Unavailable,
}

impl Outcomes {
    /// Whether the running app's outcomes are watched for the next build, waiting up to
    /// [`SUBSCRIBE_WAIT`] for an app that is still starting. An app still connecting then is
    /// said so and its build taken as handed; one whose watch ended (a build without the agent,
    /// a refused subscription) is said so once, and its builds are taken as handed.
    fn watched(&mut self) -> bool {
        let Self::Watching(watch) = self else {
            return false;
        };
        match watch.subscribed(Instant::now() + SUBSCRIBE_WAIT) {
            Ok(true) => true,
            Ok(false) => {
                let _ = ui::warning(
                    "the app's agent does not answer yet; this build is taken as loaded",
                );
                false
            }
            Err(why) => {
                let _ = ui::warning(format!(
                    "the app reports no reload outcome ({why}); a build it fails to load is not \
                     restarted"
                ));
                *self = Self::Unavailable;
                false
            }
        }
    }

    /// What the running app did with the build at `version`, waiting up to
    /// [`OUTCOME_DEADLINE`] for it. A watch that ended meanwhile (the app exited, its agent
    /// went) restarts the process.
    fn settle(&mut self, version: placement::Version) -> Settled {
        let Self::Watching(watch) = self else {
            return Settled::RestartProcess("the app's outcomes are not watched".to_owned());
        };
        let revision =
            NonZeroU64::new(version.revision).expect("BUG: the placer mints revisions from 1");
        match watch.wait_for(revision, Instant::now() + OUTCOME_DEADLINE) {
            Ok(answer) => Settled::of(answer.as_ref()),
            Err(why) => {
                *self = Self::Unavailable;
                Settled::RestartProcess(format!("its agent's connection ended ({why})"))
            }
        }
    }

    /// The outcomes of an app started with `agent`'s session, watched from its start.
    fn of_started(agent: Option<&Session>) -> Self {
        match agent {
            Some(session) => match OutcomeWatch::start(session.credentials().clone()) {
                Ok(watch) => Self::Watching(watch),
                Err(why) => {
                    let _ =
                        ui::warning(format!("the app's reload outcomes are not watched: {why}"));
                    Self::Unavailable
                }
            },
            None => Self::Unavailable,
        }
    }
}

/// A binary of a package: its id and the target's name.
#[derive(Debug, Clone)]
struct HostBinary {
    package: cargo_metadata::PackageId,
    name: String,
}

/// The host executable a worker host's build wrote, and the copy it runs from.
struct HostBuild {
    built: launch::BuiltExecutable,
    staged: staged::StagedExecutable,
}

impl WorkerHost {
    fn worker_path(&self) -> CliResult<PathBuf> {
        worker_dylib_path(
            &self.project.workspace_root,
            &self.project.config.worker_lib,
            self.profile.as_deref(),
        )
    }

    fn types_src(&self) -> Option<PathBuf> {
        self.project
            .config
            .types_watch
            .as_ref()
            .map(|p| self.project.config_dir.join(p))
    }

    /// The cargo flags that select the host's reload build: its
    /// `reload_feature` with its default features off (which also turns off
    /// the worker's, the two being built in one invocation). Empty for a host
    /// whose default build installs the hook.
    fn host_feature_args(&self) -> Vec<String> {
        self.project
            .config
            .reload_feature
            .as_ref()
            .map_or_else(Vec::new, |feature| {
                vec![
                    "--no-default-features".to_owned(),
                    "--features".to_owned(),
                    format!("{}/{feature}", self.project.config.host_package),
                ]
            })
    }

    /// Build worker + host in ONE invocation — see `run_cargo_build_packages` — and stage the
    /// host's executable for the next host to run from; a build that failed answers its
    /// compiler errors, and one whose host could not be staged answers none, having said why.
    /// The build is reported done once its host is staged.
    fn build_both(&mut self) -> Result<(), Diagnostics> {
        let feature_args = self.host_feature_args();
        let config = &self.project.config;
        let host_binary = &self.host_binary;
        let staging = &mut self.staging;
        let mut outcome = Err(Diagnostics::new());
        timed_build(|| {
            outcome = run_cargo_build_packages(
                &[&config.worker_package, &config.host_package],
                launch::Executable::Target {
                    package: &host_binary.package,
                    name: &host_binary.name,
                },
                self.profile.as_deref(),
                self.verbose,
                &self.floor_env,
                &feature_args,
            )
            .and_then(|built| stage_host(staging, built, &config.host_package));
            outcome.is_ok()
        });
        let host = outcome?;
        // A host the build left running keeps its copy; the copies of the builds between go.
        if let Some(staging) = &self.staging {
            let running = self.running.iter();
            staging.remove_others(&running.chain([&host.staged]).collect::<Vec<_>>());
        }
        self.host = Some(host);
        Ok(())
    }

    /// Stage the freshly built worker, placed as `placed`, and point the
    /// sidecar at it with the version the placement mints, which it returns with the staged path.
    fn publish(&mut self, placed: placement::Placed) -> CliResult<(PathBuf, placement::Version)> {
        let canonical = self.worker_path()?;
        let staged = stage_worker_artifact(&canonical, &canonical, true)?;
        let version = self
            .placer
            .stage(placed)
            .map_err(|exhausted| CliError::RunFailed {
                details: exhausted.to_string(),
            })?;
        publish_worker_plugin(&canonical, &staged, version)?;
        Ok((staged, version))
    }

    /// Warns of each static of the worker crate that `sources`, as read before the build that
    /// succeeded, declare and the run has not warned of (ADR-0394 §5).
    fn warn_statics(&mut self, sources: &placement::Shapes) -> CliResult<()> {
        let found = self.statics.new_in(sources);
        if let Some(warning) = statics::warning(&found, reported_path) {
            ui::warning(warning)?;
        }
        Ok(())
    }

    /// The worker crate's sources as they are now, read before a build so
    /// that an edit saved while it runs is placed with the build after it.
    fn sources(&self) -> placement::Shapes {
        placement::Shapes::read(&self.logic_root)
    }

    /// Places the edit to `paths` (ADR-0393 §2), once its build succeeded,
    /// with `sources` read before that build. The worker crate is the
    /// reloadable one: every `.rs` file under it is placed by its shape,
    /// whichever files the save named, and another file of it that its last
    /// build read takes a restart; one it did not read (an editor's scratch
    /// file) changes nothing. A file of the types crate is a dependency.
    fn place(
        &self,
        sources: placement::Shapes,
        paths: &[PathBuf],
        requested: Option<placement::Tier>,
    ) -> placement::Placed {
        self.placer.place(sources, &self.changes(paths), requested)
    }

    /// The files of `paths` that are not sources of the worker crate and
    /// change what a build places.
    fn changes(&self, paths: &[PathBuf]) -> Vec<placement::Changed> {
        let read = self.read_by_worker_build();
        paths
            .iter()
            .map(|path| canonical_or_given(path))
            .filter_map(|path| {
                if !path.starts_with(&self.logic_root) {
                    Some(placement::Changed::Dependency { path })
                } else if path.extension().is_some_and(|ext| ext == "rs") || !read.contains(&path) {
                    None
                } else {
                    Some(placement::Changed::Read { path })
                }
            })
            .collect()
    }

    /// The files the worker's last build read, from the dependency
    /// information cargo writes beside it; empty when there is none yet.
    fn read_by_worker_build(&self) -> std::collections::BTreeSet<PathBuf> {
        self.worker_path().map_or_default(|artifact| {
            read_by_build(&artifact.with_extension("d"), &self.project.workspace_root)
        })
    }

    /// Starts the host the last build staged, on the worker at `worker_plugin`, with the library
    /// path `cargo run` sets (`launch::command`); the older hosts' copies go, since their processes
    /// have stopped. The host is given the run's session, whose endpoint the stopped host may
    /// have left behind.
    fn spawn_host(&mut self, worker_plugin: &Path) -> CliResult<AppChild> {
        let host = self.host.as_ref().ok_or_else(|| CliError::RunFailed {
            details: "no host was built to start".to_owned(),
        })?;
        let toolchain = self
            .toolchain_libraries
            .get_or_init(launch::toolchain_libraries)
            .as_deref();
        let mut cmd = launch::command(&host.staged.path, &host.built, toolchain);
        cmd.envs(self.floor_env.iter().map(|(name, value)| (*name, value)));
        if let Some(session) = &self.agent {
            session.clear_endpoint();
            session.apply(&mut cmd);
        }
        with_registration(&mut cmd, self.register_associations);
        with_asset_root(
            &mut cmd,
            &std::env::current_dir().context("failed to resolve application directory")?,
        );
        cmd.env(env::WORKER_PLUGIN, worker_plugin);
        cmd.env(env::HOT_RELOAD, "1");
        let spawned = spawn_child(cmd, "Failed to spawn host application")?;
        // The new host's agent is watched from its start, and the earlier host's watch goes.
        self.outcomes = Outcomes::of_started(self.agent.as_ref());
        if let Some(staging) = &self.staging {
            staging.remove_others(&[&host.staged]);
        }
        self.running = Some(host.staged.clone());
        Ok(spawned)
    }
}

impl ReloadStrategy for WorkerHost {
    fn watch_paths(&self) -> Vec<(PathBuf, bool)> {
        let mut paths = vec![(
            self.project
                .config_dir
                .join(&self.project.config.logic_watch),
            true,
        )];
        if let Some(types) = self.types_src() {
            paths.push((types, true));
        }
        paths
    }

    fn build_and_spawn(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        let sources = self.sources();
        if let Err(errors) = self.build_both() {
            return Ok(Reload::from(Reloaded::Failed(errors)));
        }
        self.warn_statics(&sources)?;
        let placed = self.place(sources, &[], Some(placement::Tier::ProcessRestart));
        let reason = placed_reason(&placed.placement, &[]);
        self.start_host(placed, reason, child)
    }

    /// `R`: build beside the running host, and replace it with a fresh host on the build once it
    /// succeeded; a build error leaves the host running.
    fn restart(&mut self, child: &mut Option<AppChild>) -> CliResult<Reload> {
        let sources = self.sources();
        if let Err(errors) = self.build_shown() {
            reap_exited(child);
            if child.is_some() {
                ui::warning(
                    "Build failed — the host keeps running (fix errors and save to retry)",
                )?;
            } else {
                ui::warning("Build failed — fix errors and save to retry")?;
            }
            return Ok(Reload::from(Reloaded::Failed(errors)));
        }
        self.warn_statics(&sources)?;
        let placed = self.place(sources, &[], Some(placement::Tier::ProcessRestart));
        let reason = placed_reason(&placed.placement, &[]);
        stop_and_report(child);
        self.start_host(placed, reason, child)
    }

    fn on_change(&mut self, paths: &[PathBuf], child: &mut Option<AppChild>) -> CliResult<Reload> {
        // The old host runs until the build succeeds, so a build error leaves its window on
        // screen: it runs from a staged copy, which the build never writes.
        ui::step("Rebuilding worker...")?;
        // Rebuild the worker TOGETHER with the host, in the normal target dir:
        // building the worker alone gave it a different compiled instance of
        // the shared framework crates and its `TypeId`s stopped matching the
        // host's. A host the edit does not reach is not relinked.
        // The sources are read before the build: an edit saved while it runs
        // is then placed with the build after it, never staged as this one's.
        let sources = self.sources();
        if let Err(errors) = self.build_shown() {
            // The failure is reported with the edit it built, placed as the build that next
            // succeeds will place it; that build compares the sources whole, and the other
            // files this edit changed are held for it.
            let reason = placed_reason(&self.place(sources, paths, None).placement, paths);
            let changes = self.changes(paths);
            self.placer.hold(changes);
            ui::warning("Build failed — fix errors and save to retry")?;
            return Ok(Reload::placed(Reloaded::Failed(errors), reason));
        }
        self.warn_statics(&sources)?;
        let placed = self.place(sources, paths, None);
        let reason = placed_reason(&placed.placement, paths);
        if placed.placement.tier > placement::Tier::Reassemble {
            // The worker cannot restart in the process: its `State` types are
            // linked into the host, so a changed shape replaces the process.
            ui::step("The edit cannot reload in the running host — restarting it")?;
            stop_and_report(child);
            return self.start_host(placed, reason, child);
        }
        // A host that exited while the worker built is reported as that exit,
        // and one that cannot be polled is stopped, so a successor never runs
        // beside it.
        let host_alive = matches!(child.as_mut().map(|host| host.try_wait()), Some(Ok(None)));
        if host_alive {
            // Subscribed before the build is published: a subscription hears only later
            // outcomes.
            let watched = self.outcomes.watched();
            let kept = kept_code::reported(&placed.kept, reported_path);
            let (staged, version) = self.publish(placed)?;
            // The host's artifact watcher wakes it for the new worker, and its agent says what
            // the host did with it (ADR-0393 §5).
            if !watched {
                ui::success("Worker rebuilt — the running host is reloading it")?;
                return Ok(Reload::placed(
                    Reloaded::applied(ReloadTier::Reassemble).kept(kept),
                    reason,
                ));
            }
            ui::step("Worker rebuilt — waiting for the running host to reload it")?;
            let reloaded = match self.outcomes.settle(version) {
                Settled::Applied(reloaded) => {
                    ui::success("The running host reloaded the worker")?;
                    reloaded
                }
                Settled::RestartProcess(why) => {
                    ui::warning(format!(
                        "The host did not reload the worker: {why} — restarting it"
                    ))?;
                    stop_and_report(child);
                    let host = self.spawn_host(&staged)?;
                    announce_started(&host, "Host restarted");
                    *child = Some(host);
                    Reloaded::applied(ReloadTier::ProcessRestart)
                }
            };
            return Ok(Reload::placed(reloaded.kept(kept), reason));
        }
        stop_and_report(child);
        let (staged, _) = self.publish(placed)?;
        let host = self.spawn_host(&staged)?;
        announce_started(&host, "Host restarted");
        *child = Some(host);
        Ok(Reload::placed(
            Reloaded::applied(ReloadTier::ProcessRestart),
            Some(ReloadReason::NotRunning),
        ))
    }

    fn reload_label(&self) -> &'static str {
        "Rebuild worker (hot reload)"
    }
}

impl WorkerHost {
    /// [`Self::build_both`] beside a running host, shown over its windows: that it runs, then
    /// how it ended ([`build_report::finished`]).
    fn build_shown(&mut self) -> Result<(), Diagnostics> {
        self.show(BuildState::Building);
        let built = self.build_both();
        self.show(build_report::finished(&built));
        built
    }

    /// Show `state` over the running host's windows, unless `--no-build-overlay`.
    fn show(&self, state: BuildState) {
        if let Some(reporter) = &self.build_report {
            reporter.report(state);
        }
    }

    /// Publish the worker built for `placed` and start a host on it, for `reason`.
    fn start_host(
        &mut self,
        placed: placement::Placed,
        reason: Option<ReloadReason>,
        child: &mut Option<AppChild>,
    ) -> CliResult<Reload> {
        let (staged, _) = self.publish(placed)?;
        let host = self.spawn_host(&staged)?;
        ui::emit(
            "run.app.start",
            &serde_json::json!({ "pid": host.id(), "worker": staged }),
        );
        ui::success(format!(
            "Host started (PID {}) — worker at {}",
            host.id(),
            style(staged.display()).dim()
        ))?;
        *child = Some(host);
        Ok(Reload::placed(
            Reloaded::applied(ReloadTier::ProcessRestart),
            reason,
        ))
    }
}

/// `path` canonical, or, for a file that is gone, its directory canonical
/// with its name: the watcher and the placer then name one file one way.
fn canonical_or_given(path: &Path) -> PathBuf {
    if let Ok(canonical) = path.canonicalize() {
        return canonical;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => parent
            .canonicalize()
            .map_or_else(|_| path.to_path_buf(), |parent| parent.join(name)),
        _ => path.to_path_buf(),
    }
}

/// The files a build read, canonical, from its dependency information `dep_info`, a relative name
/// taken in `base`, the directory the compiler ran in: cargo writes the names whole beside the file
/// it copies to the profile's directory (`<artifact>.d`), and rustc writes them as cargo named
/// them beside its own. Empty when there is none.
fn read_by_build(dep_info: &Path, base: &Path) -> std::collections::BTreeSet<PathBuf> {
    std::fs::read_to_string(dep_info).map_or_else(
        |_| std::collections::BTreeSet::new(),
        |dep_info| {
            dep_info_paths(&dep_info)
                .map(|path| canonical_or_given(&base.join(path)))
                .collect()
        },
    )
}

/// The files a cargo dependency-information file (`<artifact>.d`) names:
/// each line is `target: file file …`, with a space in a name written `\ `.
/// Cargo escapes nothing else, so a Windows path keeps its backslashes.
fn dep_info_paths(dep_info: &str) -> impl Iterator<Item = PathBuf> + '_ {
    dep_info.lines().flat_map(|line| {
        let files = line.split_once(": ").map_or("", |(_, files)| files);
        let mut names = Vec::new();
        let mut name = String::new();
        let mut chars = files.chars().peekable();
        while let Some(c) = chars.next() {
            match c {
                '\\' if chars.peek() == Some(&' ') => {
                    name.push(' ');
                    chars.next();
                }
                ' ' => {
                    if !name.is_empty() {
                        names.push(PathBuf::from(std::mem::take(&mut name)));
                    }
                }
                c => name.push(c),
            }
        }
        if !name.is_empty() {
            names.push(PathBuf::from(name));
        }
        names
    })
}

/// The warning `flui run` prints for the view types a reassemble left on an earlier build's code
/// (ADR-0394 §4), offering the restart that brings them onto this one; `None` when none is.
fn describe_behind(behind: &ViewsBehind) -> Option<String> {
    let named = behind.named().join(", ");
    let views = match (named.is_empty(), behind.omitted()) {
        (true, 0) => return None,
        (true, more) => format!("{more} view types"),
        (false, 0) => named,
        (false, more) => format!("{named} and {more} more"),
    };
    Some(format!(
        "These views keep running the code of an earlier build until a restart (R, or a \
         `flui_reload` at least at `restart`): {views}"
    ))
}

/// The warning `flui run` prints for the changed bodies a reassemble left to the state that runs
/// them as they were (ADR-0394 §4), offering the restart that runs the edit; `None` when none is.
fn describe_kept(kept: &[KeptBody]) -> Option<String> {
    if kept.is_empty() {
        return None;
    }
    let bodies = kept
        .iter()
        .map(|kept| format!("`{}` ({})", kept.body, kept.file))
        .collect::<Vec<String>>()
        .join(", ");
    Some(format!(
        "State this app keeps runs these bodies as they were until a restart (R): {bodies}"
    ))
}

/// `reason` as `flui run` prints it.
fn describe_reason(reason: &ReloadReason) -> String {
    match reason {
        ReloadReason::Bodies { file } => format!("only function bodies changed ({file})"),
        ReloadReason::Shape { file, item } => format!("the shape of `{item}` changed in {file}"),
        ReloadReason::Source { file } => format!("{file} was added or removed"),
        ReloadReason::Unplaced { file } => format!("{file} changed and is not placed by its shape"),
        ReloadReason::Dependency { file } => format!("{file} is a dependency of the reloaded code"),
        ReloadReason::Edited { file } => format!("{file} changed"),
        ReloadReason::NotRunning => "the app was not running, so a new process started".to_owned(),
        ReloadReason::Requested => "asked for".to_owned(),
        _ => "for a reason this build does not know".to_owned(),
    }
}

/// The reason of `placement`, for an edit that saved `paths`: `None` when it names none, a
/// placement of function bodies whose save named no Rust source (a file the build does not
/// read, or `r` with nothing saved), which is then reported by what started it.
fn placed_reason(placement: &placement::Placement, paths: &[PathBuf]) -> Option<ReloadReason> {
    use placement::Reason;

    Some(match &placement.reason {
        Reason::Bodies => ReloadReason::Bodies {
            file: reported_path(
                paths
                    .iter()
                    .find(|path| path.extension().is_some_and(|extension| extension == "rs"))?,
            ),
        },
        Reason::Shape { file, item } => ReloadReason::Shape {
            file: reported_path(file),
            item: item.clone(),
        },
        Reason::File { file } => ReloadReason::Source {
            file: reported_path(file),
        },
        Reason::Unplaced { file } => ReloadReason::Unplaced {
            file: reported_path(file),
        },
        Reason::Dependency { file } => ReloadReason::Dependency {
            file: reported_path(file),
        },
        Reason::Requested => ReloadReason::Requested,
    })
}

/// Infix marking a staged (versioned) worker artifact, mirroring
/// `hot-lib-reloader`'s `-hot-` shadow-file convention. It keeps staged names
/// disjoint from the canonical output and from cargo's own `.d`/dep artifacts,
/// so pruning staged files can never remove a file cargo owns.
const STAGING_INFIX: &str = "-hot-";

/// Copy a freshly built worker into a **content-addressed** staging file the
/// host can load, and return that path.
///
/// The staged name embeds a hash of the built bytes (`{stem}-hot-{hash}{ext}`),
/// which is what makes an in-process reload actually reload on macOS: dyld is a
/// deferred-unmap runtime, so re-opening the *same* path can serve the retained,
/// stale image instead of the rebuilt one. A fixed A/B slot pair (the previous
/// scheme) hit exactly that: once both slots existed the path stopped changing
/// and every later rebuild was served from cache. Because the name tracks the
/// content, a rebuild that produces different bytes yields a different path — and
/// a rebuild that produces *identical* bytes reuses the existing file untouched,
/// never rewriting a mapping the host may still have loaded.
///
/// Staging exists independently of macOS: on Windows the canonical output is
/// locked by the running host, so the host loads the copy instead. The `use_staging`
/// flag preserves the direct-load path for callers that do not need it.
fn stage_worker_artifact(built: &Path, canonical: &Path, use_staging: bool) -> CliResult<PathBuf> {
    stage_worker_artifact_before_publish(built, canonical, use_staging, |_| {})
}

fn stage_worker_artifact_before_publish(
    built: &Path,
    canonical: &Path,
    use_staging: bool,
    before_publish: impl FnOnce(&Path),
) -> CliResult<PathBuf> {
    if !use_staging {
        return Ok(built.to_path_buf());
    }

    let parent = canonical.parent().ok_or_else(|| CliError::BuildFailed {
        platform: "desktop".to_string(),
        details: "worker dylib path has no parent directory".to_string(),
    })?;
    std::fs::create_dir_all(parent).context("failed to create worker staging directory")?;

    let ext = canonical
        .extension()
        .map_or_default(|e| format!(".{}", e.to_string_lossy()));
    let stem = canonical
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("worker");

    // Read once and hash the exact bytes that are written, so the name can never
    // disagree with the content (a read-then-copy would open a window where the
    // file changes between hashing and copying).
    let bytes = std::fs::read(built).with_context(|| {
        format!(
            "failed to read the freshly built worker at {}",
            built.display()
        )
    })?;
    use sha2::{Digest, Sha256};
    use std::fmt::Write as _;
    let hash = Sha256::digest(&bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, byte| {
            write!(hex, "{byte:02x}").expect("BUG: writing to a String cannot fail");
            hex
        });
    let dest = parent.join(format!("{stem}{STAGING_INFIX}{hash}{ext}"));

    // SHA-256 content identity makes path reuse deliberate for identical builds.
    // As with other content-addressed caches, cryptographic collisions are outside
    // this identity contract. Leave an existing file
    // in place — rewriting a shared library the host may have mapped is what the
    // deferred-unmap hazard turns into a stale image.
    if dest.exists() {
        let existing = std::fs::read(&dest)
            .with_context(|| format!("failed to verify staged worker at {}", dest.display()))?;
        if existing != bytes {
            return Err(CliError::BuildFailed {
                platform: "desktop".to_string(),
                details: format!(
                    "staged worker content differs from its identity at {}; refusing to overwrite a potentially loaded image",
                    dest.display()
                ),
            });
        }
        return Ok(dest);
    }

    // Publish complete immutable bytes without replacing a concurrent winner.
    // Copying cargo's signed Mach-O bytes retains their signature; signing after
    // publication would change the content identity of a possibly mapped image.
    use std::io::Write;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)
        .context("failed to create temporary worker snapshot")?;
    temporary
        .write_all(&bytes)
        .context("failed to write temporary worker snapshot")?;
    before_publish(temporary.path());
    match temporary.persist_noclobber(&dest) {
        Ok(_) => {}
        Err(failure) if failure.error.kind() == std::io::ErrorKind::AlreadyExists => {
            let existing = std::fs::read(&dest).with_context(|| {
                format!(
                    "failed to verify concurrent staged worker at {}",
                    dest.display()
                )
            })?;
            if existing != bytes {
                return Err(CliError::BuildFailed {
                    platform: "desktop".to_string(),
                    details: format!(
                        "staged worker content differs from its identity at {}; refusing to overwrite a potentially loaded image",
                        dest.display()
                    ),
                });
            }
            return Ok(dest);
        }
        Err(failure) => {
            return Err(failure.error).with_context(|| {
                format!("failed to publish worker snapshot at {}", dest.display())
            });
        }
    }

    prune_stale_staged_workers(parent, stem, &ext, &dest);

    Ok(dest)
}

/// Best-effort removal of superseded staged workers. Errors are ignored: a file
/// may still be mapped by a running host (Windows locks it; macOS defers the
/// unmap), and a leftover staged file is harmless. `keep` is never removed.
fn prune_stale_staged_workers(parent: &Path, stem: &str, ext: &str, keep: &Path) {
    let prefix = format!("{stem}{STAGING_INFIX}");
    let Ok(entries) = std::fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if name.starts_with(&prefix) && name.ends_with(ext) {
            let _ = std::fs::remove_file(&path);
        }
    }
}

/// The manifest `flui_hot_reload::BuildManifest` reads, of a worker or an image, written here
/// with a struct of the CLI's own because the CLI is published without that package;
/// `the_worker_manifest_is_the_one_flui_hot_reload_reads` holds the two to one format.
#[derive(serde::Serialize)]
struct BuildManifest<'a> {
    path: &'a Path,
    layout: u64,
    revision: u64,
}

/// Write `.flui_worker_plugin` next to the canonical dylib, naming the staged
/// image the host loads (so a locked canonical file is never overwritten) and
/// the version minted for it.
fn publish_worker_plugin(
    canonical: &Path,
    load_path: &Path,
    version: placement::Version,
) -> CliResult<()> {
    write_build_manifest(&worker_plugin_manifest_path(canonical), load_path, version)
}

/// Write the build manifest `manifest`, naming the staged file `load_path` and the version
/// minted for it. Written whole and renamed into place, so the app never reads half of it.
fn write_build_manifest(
    manifest: &Path,
    load_path: &Path,
    version: placement::Version,
) -> CliResult<()> {
    use std::io::Write as _;

    let dir = manifest.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).context("failed to create the build manifest's directory")?;
    let json = serde_json::to_vec(&BuildManifest {
        path: load_path,
        layout: version.layout,
        revision: version.revision,
    })
    .context("the staged build's path is not UTF-8")?;
    let mut temporary =
        tempfile::NamedTempFile::new_in(dir).context("failed to create the build manifest")?;
    temporary
        .write_all(&json)
        .context("failed to write the build manifest")?;
    temporary
        .persist(manifest)
        .map_err(|failure| failure.error)
        .with_context(|| format!("failed to write {}", manifest.display()))?;
    Ok(())
}

fn worker_plugin_manifest_path(canonical: &Path) -> PathBuf {
    canonical.parent().map_or_else(
        || PathBuf::from(".flui_worker_plugin"),
        |dir| dir.join(".flui_worker_plugin"),
    )
}

/// Stages `built`, the host executable a worker build selected, in `staging`, which the first
/// build opens under the profile's output and the run keeps; a build that selected none, or a
/// copy that cannot be made, is refused with no compiler errors, having said why.
fn stage_host(
    staging: &mut Option<staged::Staging>,
    built: Option<launch::BuiltExecutable>,
    host_package: &str,
) -> Result<HostBuild, Diagnostics> {
    let refused = |why: String| {
        let _ = ui::error(why);
        Diagnostics::new()
    };
    let built = built.ok_or_else(|| {
        refused(format!(
            "cargo build reported no binary of `{host_package}` to start"
        ))
    })?;
    if staging.is_none() {
        let output = launch::profile_output(&built.path).unwrap_or_else(|| Path::new("."));
        *staging = Some(staged::Staging::open(output).map_err(|error| {
            refused(format!(
                "failed to open the host's staging directory: {error}"
            ))
        })?);
    }
    let staging = staging
        .as_ref()
        .expect("BUG: the staging directory is opened above");
    let staged = staging.stage(&built.path).map_err(|error| {
        refused(format!(
            "failed to stage {} for the host to run: {error}",
            built.path.display()
        ))
    })?;
    Ok(HostBuild { built, staged })
}

/// Build one or more packages in a **single** cargo invocation.
///
/// The worker `cdylib` and the host binary are not independent: both link the
/// shared framework crates (`flui-view`, `flui-widgets`, …), and each of those
/// crates must be the *same compiled instance* on both sides. Cargo unifies
/// dependency features **per invocation**, so building the worker with
/// `cargo build -p worker` and the host with `cargo build -p host` can resolve a
/// shared crate with different feature sets. Two instances of `flui-widgets`
/// mean two `-C metadata` hashes and therefore two different
/// `TypeId::of::<T>()` values for the *same* type — Rust's `TypeId` is stable
/// only within one compiled instance of a crate.
///
/// This is not theoretical: the inherited-view lookup that `GestureDetector`
/// performs in `init_state` (`GestureArenaScope::of`) keys a `HashMap<TypeId,
/// ElementId>` on the host side. With a split instance the worker's `TypeId`
/// misses the host's map and the first frame panics with
/// "gesture consumers must be mounted beneath GestureArenaScope" — the exact
/// failure that made `flui run` unusable whenever host and worker were built
/// separately. Passing every `-p` flag to one `cargo build` makes cargo unify
/// once, so both binaries link one instance and the `TypeId`s agree.
///
/// `feature_args` are the host's feature flags (`WorkerHost::host_feature_args`), and
/// `executable` names, among the binaries the build wrote, the one `spawn_host` starts.
fn run_cargo_build_packages(
    packages: &[&str],
    executable: launch::Executable<'_>,
    profile: Option<&str>,
    verbose: bool,
    floor_env: &[(&'static str, String)],
    feature_args: &[String],
) -> Result<Option<launch::BuiltExecutable>, Diagnostics> {
    let mut cmd = Command::new("cargo");
    cmd.arg("build");
    cmd.envs(floor_env.iter().map(|(name, value)| (*name, value)));
    for package in packages {
        cmd.args(["-p", package]);
    }
    cmd.args(feature_args);

    if let Some(prof) = profile {
        cmd.args(["--profile", prof]);
    }

    if verbose {
        cmd.arg("--verbose");
    }

    launch::build(cmd, executable)
}

/// Where `cargo build` in `workspace_root` leaves the worker library: the
/// target-dir cargo uses (`CARGO_TARGET_DIR`, `build.target-dir`, the
/// workspace's `target/`), then the directory cargo names after `profile`.
fn worker_dylib_path(
    workspace_root: &Path,
    worker_lib: &str,
    profile: Option<&str>,
) -> CliResult<PathBuf> {
    use crate::build::util::cargo::{profile_dir, target_directory};
    let mut path = target_directory(workspace_root)
        .map_err(CliError::Build)?
        .join(profile_dir(profile.unwrap_or("dev")));
    #[cfg(windows)]
    {
        path.push(format!("{worker_lib}.dll"));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        path.push(format!("lib{worker_lib}.so"));
    }
    #[cfg(target_os = "macos")]
    {
        path.push(format!("lib{worker_lib}.dylib"));
    }
    Ok(path)
}

fn find_worker_hot_reload_project() -> CliResult<Option<WorkerHotReloadProject>> {
    let Some((config_dir, config)) = crate::config::find_flui_config()? else {
        return Ok(None);
    };
    let Some(hot_reload) = config.hot_reload else {
        return Ok(None);
    };
    let workspace_root =
        find_workspace_root(&config_dir).ok_or_else(|| CliError::NotFluiProject {
            reason: "Could not find Cargo workspace root for worker hot reload".to_string(),
        })?;
    Ok(Some(WorkerHotReloadProject {
        config: hot_reload,
        config_dir,
        workspace_root,
    }))
}

fn find_workspace_root(start: &Path) -> Option<PathBuf> {
    let mut dir = start.to_path_buf();
    loop {
        let cargo = dir.join("Cargo.toml");
        if cargo.exists()
            && let Ok(content) = std::fs::read_to_string(&cargo)
            && content.contains("[workspace]")
        {
            return Some(dir);
        }
        if !dir.pop() {
            break;
        }
    }
    None
}

#[derive(serde::Deserialize)]
struct ProjectMetadata {
    packages: Vec<ProjectPackage>,
}

#[derive(serde::Deserialize)]
struct ProjectPackage {
    /// The package id, as `cargo metadata` prints it.
    id: String,
    manifest_path: PathBuf,
    dependencies: Vec<ProjectDependency>,
}

/// What `flui run` found in the working directory.
enum Project {
    /// A single application package (`cargo run` is the entry point).
    Application {
        /// The binary `cargo run` would run, which every cargo command of
        /// the run names.
        selected: crate::build::util::cargo::CargoTarget,
    },
    /// A host/worker workspace declared by `flui.toml`'s `[hot_reload]`.
    Worker(WorkerHotReloadProject),
}

#[derive(serde::Deserialize)]
struct ProjectDependency {
    name: String,
    kind: Option<String>,
}

/// Cargo resolves aliases and workspace inheritance; only normal declarations
/// identify an application, not its test or build tooling.
fn has_flui_dependency(dependencies: &[ProjectDependency]) -> bool {
    dependencies.iter().any(|dependency| {
        dependency.kind.is_none()
            && matches!(
                dependency.name.as_str(),
                "flui" | "flui-app" | "flui-widgets"
            )
    })
}

/// Whether the application `selected` names (a package id), the binary the
/// run builds, is a FLUI app.
/// `manifest`, the directory's, has to be a package: a virtual workspace
/// root is refused.
fn metadata_identifies_project(bytes: &[u8], manifest: &Path, selected: &str) -> CliResult<bool> {
    let metadata: ProjectMetadata = serde_json::from_slice(bytes)
        .context("could not decode Cargo metadata; expected --format-version 1 JSON")?;
    let manifest = manifest
        .canonicalize()
        .context("could not resolve project Cargo.toml")?;
    let mut has_package = false;
    for package in &metadata.packages {
        let package_manifest = package
            .manifest_path
            .canonicalize()
            .context("could not resolve a package manifest reported by Cargo")?;
        has_package |= package_manifest == manifest;
    }
    if !has_package {
        return Err(CliError::NotFluiProject {
            reason: "Cargo metadata contains no package for this Cargo.toml; run from an application package directory, not a virtual workspace root".into(),
        });
    }
    let package = metadata
        .packages
        .iter()
        .find(|package| package.id == selected)
        .ok_or_else(|| CliError::NotFluiProject {
            reason: format!(
                "Cargo metadata contains no package `{selected}`, the one `cargo run` builds here"
            ),
        })?;
    Ok(has_flui_dependency(&package.dependencies))
}

/// Ensure we're in a FLUI project directory and say which kind. An
/// application is read from the binary `cargo run` builds there
/// ([`run_selection`]), which at a workspace root that is a package itself
/// is a default member's: its dependencies say whether it is a FLUI app and
/// which crate carries the build switches
/// ([`CargoTarget::framework`](crate::build::util::cargo::CargoTarget::framework)).
fn ensure_flui_project() -> CliResult<Project> {
    if let Some(project) = find_worker_hot_reload_project()? {
        return Ok(Project::Worker(project));
    }

    let cargo_toml = Path::new("Cargo.toml");

    if !cargo_toml.exists() {
        return Err(CliError::NotFluiProject {
            reason: "Cargo.toml not found".to_string(),
        });
    }

    let output = Command::new("cargo")
        .args([
            "metadata",
            "--no-deps",
            "--format-version",
            "1",
            "--manifest-path",
        ])
        .arg(cargo_toml)
        .output()
        .context("could not run cargo metadata; ensure Cargo is installed and on PATH")?;
    if !output.status.success() {
        return Err(CliError::NotFluiProject {
            reason: format!(
                "cargo metadata failed; fix the project manifest: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        });
    }
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    let selected = run_selection(&root).map_err(|error| CliError::NotFluiProject {
        reason: format!(
            "`flui run` needs the one binary `cargo run` would run here; a library is run \
             with `flui test` or from an app crate: {error}"
        ),
    })?;
    if !metadata_identifies_project(&output.stdout, cargo_toml, &selected.package_id().repr)? {
        return Err(CliError::NotFluiProject {
            reason: "normal dependency on flui (or legacy flui-app/flui-widgets) not found in the package `cargo run` builds here".into(),
        });
    }

    Ok(Project::Application { selected })
}

/// Execute scene-only hot-reload mode for Android.
///
/// Watches the scene crate's `src/` directory for changes and rebuilds/pushes
/// the scene plugin `.so` to the device without restarting the app.
/// A host app that installs `flui_hot_reload::ScenePluginHook` with
/// `AppConfig::dev_reload` detects the new `.so` via mtime polling and
/// reloads it; the Android runner warns when the library is on the device but
/// no hook is installed.
///
/// The plugin goes to the device `device` names (as `flui run --device`
/// resolves it), or to the one Android device `adb` sees online, and into the
/// application `package` names, or `flui.toml`'s `[app] id`.
pub(crate) fn execute_scene(
    scene_crate: &str,
    package: Option<&str>,
    device: Option<&str>,
    target: &str,
    release: bool,
) -> CliResult<()> {
    use crate::build::android::AndroidBuilder;

    let workspace_root = std::env::current_dir()?;
    let package = match package {
        Some(package) => crate::app_id::AppId::try_new(package)?,
        None => {
            FluiConfig::load_from(&workspace_root.join("flui.toml"))
                .context("flui.toml names the application (`[app] id`); or pass --package")?
                .app
                .id
        }
    };
    let device = scene_device(device)?;
    let adb = find_adb()?;
    let api_level = crate::config::project_floors(&workspace_root)?.android_api();

    let mode = if release { "release" } else { "debug" };
    ui::intro(style(" flui run --scene ").on_magenta().black())?;
    ui::info(format!(
        "Scene hot-reload: {} ({}, {})",
        style(scene_crate).cyan(),
        style(target).cyan(),
        style(mode).cyan()
    ))?;
    ui::info(
        "The app loads the plugin only if it installs `flui_hot_reload::ScenePluginHook`          with `AppConfig::dev_reload`",
    )?;

    let builder = AndroidBuilder::new(&workspace_root).map_err(|e| CliError::BuildFailed {
        platform: "android".to_string(),
        details: e.to_string(),
    })?;

    let lib_name = "libflui_scene.so";

    // Initial build + push
    ui::step("Building scene plugin...")?;
    let start = Instant::now();

    let rt = tokio::runtime::Runtime::new()?;
    let so_path = rt
        .block_on(builder.build_scene_plugin(target, scene_crate, api_level, release))
        .map_err(|e| CliError::BuildFailed {
            platform: "android".to_string(),
            details: e.to_string(),
        })?;

    ui::success(format!(
        "Built in {:.2}s: {}",
        start.elapsed().as_secs_f64(),
        style(so_path.display()).dim()
    ))?;

    ui::step(format!("Pushing to {}...", device.name))?;
    rt.block_on(builder.push_scene_plugin(&adb, &device.serial, &so_path, &package, lib_name))
        .map_err(|e| CliError::BuildFailed {
            platform: "android".to_string(),
            details: e.to_string(),
        })?;
    ui::success("Plugin pushed to device")?;

    // Watch scene crate src/ for changes
    let primary = workspace_root
        .join("examples")
        .join(scene_crate.replace("flui-", ""))
        .join("src");
    let alternative = workspace_root
        .join("examples")
        .join(scene_crate)
        .join("src");
    let scene_src = if primary.exists() {
        primary
    } else if alternative.exists() {
        alternative
    } else {
        return Err(CliError::BuildFailed {
            platform: "android".to_string(),
            details: format!(
                "Scene crate src/ not found at {} or {}",
                primary.display(),
                alternative.display()
            ),
        });
    };

    ui::info(format!(
        "Watching {} for changes...",
        style(scene_src.display()).dim()
    ))?;

    let mut watcher = SourceWatcher::try_new()
        .map_err(|e| CliError::context(e, "Failed to create file watcher"))?;

    watcher
        .watch(&scene_src, true)
        .map_err(|e| CliError::context(e, "Failed to watch scene crate"))?;

    let interrupted = install_interrupt_flag();
    loop {
        let paths = match watcher.recv_timeout(Duration::from_millis(200)) {
            Ok(paths) => paths,
            Err(RecvTimeoutError::Timeout) => {
                if interrupted.swap(false, Ordering::SeqCst) {
                    return Err(CliError::Interrupted);
                }
                continue;
            }
            Err(RecvTimeoutError::Disconnected) => break,
        };
        log_changed_paths(&paths);

        let start = Instant::now();
        ui::step("Rebuilding scene plugin...")?;

        match rt.block_on(builder.build_scene_plugin(target, scene_crate, api_level, release)) {
            Ok(so) => {
                let build_time = start.elapsed();
                ui::step("Pushing to device...")?;
                match rt.block_on(builder.push_scene_plugin(
                    &adb,
                    &device.serial,
                    &so,
                    &package,
                    lib_name,
                )) {
                    Ok(()) => {
                        ui::success(format!("Updated in {:.2}s", build_time.as_secs_f64()))?;
                    }
                    Err(e) => {
                        ui::warning(format!("Push failed: {e}"))?;
                    }
                }
            }
            Err(e) => {
                ui::warning(format!("Build failed: {e}"))?;
                ui::info("Fix errors and save to retry...")?;
            }
        }
    }

    ui::outro(style("Scene hot-reload stopped").green())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::env;

    /// The views a reassemble left behind are named in the order the app gave them, with how many
    /// more there were and the restart that brings them onto the build; none is no warning.
    #[test]
    fn the_views_left_behind_are_named_with_the_restart_offered() {
        use flui_protocol::reload::{MAX_VIEWS_BEHIND, ViewsBehind};

        assert_eq!(super::describe_behind(&ViewsBehind::new()), None);
        let two = ["Column<(Text,)>", "Row<(Text,)>"]
            .map(str::to_owned)
            .into_iter()
            .collect::<ViewsBehind>();
        assert_eq!(
            super::describe_behind(&two).as_deref(),
            Some(
                "These views keep running the code of an earlier build until a restart (R, or a \
                 `flui_reload` at least at `restart`): \
                 Column<(Text,)>, Row<(Text,)>"
            )
        );
        let past = (0..MAX_VIEWS_BEHIND + 2)
            .map(|n| format!("V{n}"))
            .collect::<ViewsBehind>();
        let warning = super::describe_behind(&past).expect("views are behind");
        assert!(warning.ends_with(", V15 and 2 more"), "{warning}");
        let counted =
            serde_json::from_value::<ViewsBehind>(serde_json::json!({ "named": [], "omitted": 5 }))
                .expect("a count alone reads");
        let warning = super::describe_behind(&counted).expect("views are behind");
        assert!(warning.ends_with("): 5 view types"), "{warning}");

        // What the reload came to is what its report answers, the views behind included.
        let report = super::report_reload(
            super::Reload::from(super::Reloaded::reassembled(two.clone())),
            &super::Cause::Requested,
            std::time::Instant::now(),
        );
        assert_eq!(report.outcome, super::Reloaded::reassembled(two));
    }

    /// The bodies a reassemble left to kept state are named with their files and the restart
    /// offered; none is no warning, and the report carries them.
    #[test]
    fn the_kept_bodies_are_named_with_the_restart_offered() {
        use flui_protocol::reload::KeptBody;

        assert_eq!(super::describe_kept(&[]), None);
        let kept = [
            KeptBody::new("src/lib.rs".to_owned(), "refresh".to_owned()),
            KeptBody::new("src/a.rs".to_owned(), "S::tick".to_owned()),
        ];
        assert_eq!(
            super::describe_kept(&kept).as_deref(),
            Some(
                "State this app keeps runs these bodies as they were until a restart (R): \
                 `refresh` (src/lib.rs), `S::tick` (src/a.rs)"
            )
        );
        let outcome = super::Reloaded::applied(super::ReloadTier::Reassemble).kept(kept);
        let report = super::report_reload(
            super::Reload::from(outcome.clone()),
            &super::Cause::Requested,
            std::time::Instant::now(),
        );
        assert_eq!(report.outcome, outcome);
    }

    /// A stop of the app gives up at its bound when `adb` never answers, so a
    /// session's start and its end (`q`, Ctrl-C) cannot hang on a stuck server.
    #[cfg(unix)]
    #[test]
    fn a_stop_that_adb_never_answers_ends_at_its_bound() {
        // `sh -c 'sleep 30'` stands in for an `adb` that hangs: the arguments
        // the stop appends become the script's positional parameters.
        let mut adb = std::process::Command::new("sh");
        adb.args(["-c", "sleep 30"]);
        let started = std::time::Instant::now();
        super::force_stop(
            adb,
            "org.example.app",
            std::time::Duration::from_millis(200),
        );
        let took = started.elapsed();
        assert!(
            took < std::time::Duration::from_secs(5),
            "the stop waited {took:?} for an adb that never answers"
        );
    }

    /// A browser too old for the agent's link exits as an unsupported target, as Safari does,
    /// with the version it needs and nothing of a failed start; a browser that failed starting
    /// stays a generic failure.
    #[test]
    fn a_browser_too_old_for_the_agent_is_an_unsupported_target() {
        use crate::agent::browser::launch::LaunchError;
        use crate::error::exit_code;

        let refused = super::agent_start_error(
            "Firefox",
            LaunchError::Unsupported("the link needs Firefox 140 or later".to_owned()),
        );
        assert_eq!(refused.exit_code(), exit_code::USAGE);
        let told = refused.to_string();
        assert!(
            told.contains("`flui run --agent` in Firefox")
                && told.contains("needs Firefox 140 or later")
                && !told.contains("start Firefox"),
            "{told}"
        );

        let failed = super::agent_start_error(
            "Firefox",
            LaunchError::Start(std::io::Error::other("no such file")),
        );
        assert_ne!(failed.exit_code(), exit_code::USAGE);
        assert!(
            failed.to_string().contains("start Firefox for the agent"),
            "{failed}"
        );
    }

    /// `flui run` builds a host that names a `reload_feature` with that
    /// feature and its default features off, and passes nothing for one that
    /// does not, which keeps a project written before the key building as it
    /// did.
    #[test]
    fn worker_host_builds_the_reload_feature_it_is_told() {
        let host = |reload_feature: Option<&str>| super::WorkerHost {
            agent: None,
            build_report: None,
            outcomes: super::Outcomes::Unavailable,
            project: super::WorkerHotReloadProject {
                config: crate::config::HotReloadConfig {
                    host_package: "app-host".to_owned(),
                    worker_package: "app-logic".to_owned(),
                    worker_lib: "app_logic".to_owned(),
                    logic_watch: "app-logic/src".to_owned(),
                    types_watch: None,
                    reload_feature: reload_feature.map(str::to_owned),
                },
                config_dir: std::path::PathBuf::from("."),
                workspace_root: std::path::PathBuf::from("."),
            },
            profile: None,
            verbose: false,
            floor_env: Vec::new(),
            register_associations: false,
            logic_root: std::path::PathBuf::from("."),
            placer: super::placement::Placer::new(super::placement::Shapes::default()),
            statics: super::statics::Warned::default(),
            staging: None,
            host: None,
            running: None,
            host_binary: super::HostBinary {
                package: cargo_metadata::PackageId {
                    repr: "path+file:///app/host#0.1.0".to_owned(),
                },
                name: "host".to_owned(),
            },
            toolchain_libraries: std::cell::OnceCell::new(),
        };
        assert_eq!(
            host(Some("reload")).host_feature_args(),
            ["--no-default-features", "--features", "app-host/reload"]
        );
        assert_eq!(host(None).host_feature_args(), Vec::<String>::new());
    }

    /// A worker edit is placed by the worker crate's shape (ADR-0393 §2):
    /// bodies alone reload the worker in the running host, a changed shape
    /// replaces the process, since the worker's `State` types are linked
    /// into the host, and so does an edit to the types crate. A file the
    /// worker's build did not read, such as an editor's scratch file, changes
    /// nothing. Fails if a changed worker shape reloads in place.
    #[test]
    fn a_changed_worker_shape_restarts_the_process() {
        use super::placement::{Placer, Shapes, Tier};

        const LOGIC: &str = "pub struct Counter { count: u32 }\n\
                             pub fn bump(counter: &mut Counter) { counter.count += 1; }\n";
        let temp = tempfile::tempdir().expect("fixture dir");
        let logic = temp.path().join("app-logic/src");
        let types = temp.path().join("app-types/src");
        std::fs::create_dir_all(&logic).expect("the worker's sources");
        std::fs::create_dir_all(&types).expect("the types' sources");
        let source = logic.join("lib.rs");
        std::fs::write(&source, LOGIC).expect("the worker's source");
        let logic_root = super::canonical_or_given(&logic);
        let host = super::WorkerHost {
            agent: None,
            build_report: None,
            outcomes: super::Outcomes::Unavailable,
            project: super::WorkerHotReloadProject {
                config: crate::config::HotReloadConfig {
                    host_package: "app-host".to_owned(),
                    worker_package: "app-logic".to_owned(),
                    worker_lib: "app_logic".to_owned(),
                    logic_watch: "app-logic/src".to_owned(),
                    types_watch: Some("app-types/src".to_owned()),
                    reload_feature: None,
                },
                config_dir: temp.path().to_path_buf(),
                workspace_root: temp.path().to_path_buf(),
            },
            profile: None,
            verbose: false,
            floor_env: Vec::new(),
            register_associations: false,
            placer: Placer::new(Shapes::read(&logic_root)),
            statics: super::statics::Warned::default(),
            staging: None,
            host: None,
            running: None,
            host_binary: super::HostBinary {
                package: cargo_metadata::PackageId {
                    repr: "path+file:///app/host#0.1.0".to_owned(),
                },
                name: "host".to_owned(),
            },
            toolchain_libraries: std::cell::OnceCell::new(),
            logic_root,
        };
        let tier_after = |text: &str, path: &std::path::Path| {
            std::fs::write(path, text).expect("the edit");
            let tier = host
                .place(host.sources(), &[path.to_path_buf()], None)
                .placement
                .tier;
            std::fs::write(&source, LOGIC).expect("the source restored");
            tier
        };

        assert_eq!(
            tier_after(&LOGIC.replace("+= 1", "+= 2"), &source),
            Tier::Reassemble
        );
        assert_eq!(
            tier_after(&LOGIC.replace("count: u32", "count: u64"), &source),
            Tier::Restart,
            "a tier above Reassemble restarts the host"
        );
        assert_eq!(
            tier_after("pub struct Shared;\n", &types.join("lib.rs")),
            Tier::ProcessRestart
        );
        assert_eq!(
            tier_after("scratch", &logic.join(".lib.rs.swp")),
            Tier::Reassemble,
            "a file the build did not read"
        );
    }

    /// A reload's reason names what its placement found, a file by its path relative to the run
    /// with `/` between its components, and a reload its placement names nothing for by what
    /// started it: a save by its first file, a key or a call as asked for. A placement of bodies
    /// names the first Rust source the save named, and none for a save of no source. Fails if a
    /// placement's reason is mapped to another kind, a body-only edit names a file that is not a
    /// source, or the loop reports the cause over the placement.
    #[test]
    fn a_reload_is_reported_by_its_placement_or_its_cause() {
        use super::placement::{Placement, Reason, Tier};
        use super::{Cause, Reload, ReloadReason, Reloaded, placed_reason, report_reload};

        let here = std::env::current_dir().expect("the run's directory");
        let manifest = here.join("Cargo.toml");
        let source = here.join("src").join("main.rs");
        let notes = here.join("README.md");
        let at = |reason: Reason| Placement {
            tier: Tier::Restart,
            reason,
        };
        let file = |name: &str| name.to_owned();
        let rows = [
            (
                at(Reason::Bodies),
                vec![notes.clone(), source.clone()],
                Some(ReloadReason::Bodies {
                    file: file("src/main.rs"),
                }),
            ),
            (at(Reason::Bodies), vec![notes.clone()], None),
            (at(Reason::Bodies), vec![], None),
            (
                at(Reason::Shape {
                    file: source.clone(),
                    item: "struct Counter".to_owned(),
                }),
                vec![],
                Some(ReloadReason::Shape {
                    file: file("src/main.rs"),
                    item: "struct Counter".to_owned(),
                }),
            ),
            (
                at(Reason::File { file: source }),
                vec![],
                Some(ReloadReason::Source {
                    file: file("src/main.rs"),
                }),
            ),
            (
                at(Reason::Unplaced { file: notes }),
                vec![],
                Some(ReloadReason::Unplaced {
                    file: file("README.md"),
                }),
            ),
            (
                at(Reason::Dependency {
                    file: manifest.clone(),
                }),
                vec![],
                Some(ReloadReason::Dependency {
                    file: file("Cargo.toml"),
                }),
            ),
            (at(Reason::Requested), vec![], Some(ReloadReason::Requested)),
        ];
        for (placement, saved, expected) in rows {
            assert_eq!(placed_reason(&placement, &saved), expected, "{placement:?}");
        }

        let outside = std::path::Path::new("/elsewhere/Cargo.toml").to_path_buf();
        assert_eq!(
            Cause::Saved(std::slice::from_ref(&outside)).reason(),
            ReloadReason::Edited {
                file: outside.display().to_string()
            },
            "a file outside the run keeps its path"
        );
        assert_eq!(Cause::Requested.reason(), ReloadReason::Requested);

        let saved = [manifest];
        let started = std::time::Instant::now();
        let placed = Reload::placed(Reloaded::Unchanged, Some(ReloadReason::NotRunning));
        assert_eq!(
            report_reload(placed, &Cause::Saved(&saved), started).reason,
            Some(ReloadReason::NotRunning),
            "the placement's reason is the report's"
        );
        assert_eq!(
            report_reload(
                Reload::from(Reloaded::Unchanged),
                &Cause::Saved(&saved),
                started
            )
            .reason,
            Some(ReloadReason::Edited {
                file: file("Cargo.toml")
            }),
            "a reload nothing placed is reported by its cause"
        );
    }

    /// Cargo's dependency information names each file once per line, with a
    /// space in a name escaped and a Windows path's backslashes kept.
    #[test]
    fn dep_info_names_each_file_the_build_read() {
        let paths: Vec<std::path::PathBuf> = super::dep_info_paths(
            "/t/libapp.so: /src/lib.rs /src/my\\ assets/a.txt\n\n/src/lib.rs:\n\
             C:\\t\\app.dll: C:\\src\\lib.rs\n",
        )
        .collect();
        assert_eq!(
            paths,
            [
                std::path::PathBuf::from("/src/lib.rs"),
                std::path::PathBuf::from("/src/my assets/a.txt"),
                std::path::PathBuf::from("C:\\src\\lib.rs"),
            ]
        );
    }

    /// Set in the child run of `worker_path_follows_cargos_target_dir`: the
    /// fixture project it builds.
    const WORKER_FIXTURE: &str = "FLUI_WORKER_FIXTURE_ROOT";

    /// Hot reload loads the worker from where `cargo build` put it. The
    /// fixture's `.cargo/config.toml` moves the target-dir out of the
    /// project, and the `dev` profile builds into `debug/`; the worker must
    /// be found there. The build runs in a child run of this test binary, in
    /// the fixture, so the target-dir comes from the fixture's config and
    /// not from a `CARGO_TARGET_DIR` the test run inherits.
    #[test]
    fn worker_path_follows_cargos_target_dir() {
        if let Some(root) = std::env::var_os(WORKER_FIXTURE) {
            let root = std::path::PathBuf::from(root);
            assert!(
                super::run_cargo_build_packages(
                    &["worker"],
                    super::launch::Executable::Selected,
                    Some("dev"),
                    false,
                    &[],
                    &[]
                )
                .is_ok(),
                "cargo build of the fixture failed"
            );
            let path = super::worker_dylib_path(&root, "worker", Some("dev")).expect("worker path");
            assert!(path.is_file(), "no worker at {}", path.display());
            return;
        }

        let temp = tempfile::tempdir().expect("fixture dir");
        let root = temp.path().join("app");
        let external = temp.path().join("external target");
        let write = |path: &str, contents: &str| {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().expect("parent")).expect("fixture dir");
            std::fs::write(path, contents).expect("fixture file");
        };
        write(
            "Cargo.toml",
            "[workspace]\n[package]\nname = \"worker\"\nversion = \"0.1.0\"\n\
             edition = \"2024\"\n[lib]\ncrate-type = [\"cdylib\"]\n",
        );
        write("src/lib.rs", "");
        let config = toml::Table::from_iter([(
            "build".to_owned(),
            toml::Value::Table(toml::Table::from_iter([(
                "target-dir".to_owned(),
                toml::Value::String(external.to_string_lossy().into_owned()),
            )])),
        )]);
        write(
            ".cargo/config.toml",
            &toml::to_string(&config).expect("config TOML"),
        );

        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "--exact",
                "commands::run::tests::worker_path_follows_cargos_target_dir",
                "--nocapture",
            ])
            .current_dir(&root)
            .env(WORKER_FIXTURE, &root)
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR")
            .env("CARGO_NET_OFFLINE", "true")
            .output()
            .expect("fixture run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}\n{stderr}");
        // libtest exits 0 when `--exact` matches nothing; require the run.
        assert!(
            stdout.contains("1 passed"),
            "the fixture run did not run:\n{stdout}\n{stderr}"
        );
        assert!(
            external.join("debug").is_dir(),
            "cargo did not build into the configured target-dir"
        );
    }

    /// The env-var names are duplicated from `flui-hot-reload` so the CLI
    /// does not link the framework; this is the only place that proves they
    /// still agree.
    fn env_names_match_the_runtime() {
        assert_eq!(env::HOT_RELOAD, flui_hot_reload::env::HOT_RELOAD);
        assert_eq!(env::WORKER_PLUGIN, flui_hot_reload::env::WORKER_PLUGIN);
    }

    /// The manifest is written by a struct of the CLI's own, since the CLI
    /// does not link the framework; this is the only place that proves
    /// `flui_hot_reload::BuildManifest` reads what it writes, and that each
    /// staged build gets a revision of its own; a reassemble keeps the layout.
    fn the_worker_manifest_is_the_one_flui_hot_reload_reads() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let canonical = temp.path().join("libworker.so");
        let staged = temp.path().join("libworker-hot-1.so");
        let mut placer = super::placement::Placer::new(super::placement::Shapes::default());
        for revision in 1..=2 {
            let version = placer
                .stage(placer.place(super::placement::Shapes::default(), &[], None))
                .expect("a version");
            super::publish_worker_plugin(&canonical, &staged, version)
                .expect("the manifest is written");
            let manifest = flui_hot_reload::BuildManifest::read(&canonical)
                .expect("the runtime reads the CLI's manifest")
                .expect("beside the canonical library");
            assert_eq!(manifest.path(), staged);
            let version = manifest.version().expect("the CLI mints no zero");
            assert_eq!(
                (version.layout.get(), version.revision.get()),
                (1, revision)
            );
        }
        assert_eq!(
            super::worker_plugin_manifest_path(&canonical),
            flui_hot_reload::BuildManifest::beside(&canonical)
        );
    }

    /// `--register-associations` hands the application the variable it
    /// registers its URL schemes and file types by; without it the variable
    /// is not set.
    fn register_associations_sets_the_application_variable() {
        let variable = |register_associations: bool| {
            let mut cmd = std::process::Command::new("cargo");
            super::with_registration(&mut cmd, register_associations);
            cmd.get_envs()
                .find(|(name, _)| *name == env::REGISTER_ASSOCIATIONS)
                .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
        };
        assert_eq!(variable(true).as_deref(), Some(std::ffi::OsStr::new("1")));
        assert_eq!(variable(false), None);
    }

    /// A desktop run names the project's root, absolute, as the directory the
    /// application reads its assets from (ADR-0384 §4), from the project's
    /// root or a directory under it, and outside a project names none.
    fn a_desktop_run_reads_assets_from_the_project() {
        let variable = |root: &std::path::Path| {
            let mut cmd = std::process::Command::new("cargo");
            super::with_asset_root(&mut cmd, root);
            // The name `flui-native` reads (`assets::DEVELOPMENT_ROOT_VAR`).
            cmd.get_envs()
                .find(|(name, _)| *name == "FLUI_ASSET_ROOT")
                .and_then(|(_, value)| value.map(std::ffi::OsStr::to_os_string))
        };
        let project = tempfile::tempdir().expect("a temporary directory");
        std::fs::write(project.path().join("flui.toml"), "").expect("flui.toml");
        let nested = project.path().join("src/screens");
        std::fs::create_dir_all(&nested).expect("a nested directory");
        let expected = std::path::absolute(project.path()).expect("an absolute path");
        assert_eq!(
            variable(project.path()),
            Some(expected.clone().into_os_string())
        );
        assert_eq!(variable(&nested), Some(expected.into_os_string()));

        let outside = tempfile::tempdir().expect("a temporary directory");
        assert_eq!(variable(outside.path()), None);
    }

    fn device_selection_prefers_exact_id_then_name_then_unique_prefix() {
        use crate::DevicePlatform;
        use crate::commands::devices::{Device, Kind, Status};
        let device = |id: &str, name: &str| Device {
            id: id.into(),
            name: name.into(),
            platform: DevicePlatform::Ios,
            kind: Kind::Simulator,
            status: Status::Shutdown,
            details: std::collections::BTreeMap::default(),
        };
        let devices = vec![
            device("AAAA-1", "iPhone 17"),
            device("AAAA-2", "iPhone 17 Pro"),
            device("BBBB-1", "iPad Air"),
        ];
        assert_eq!(
            super::select_device(&devices, "AAAA-2").unwrap().name,
            "iPhone 17 Pro"
        );
        assert_eq!(
            super::select_device(&devices, "iphone 17").unwrap().id,
            "AAAA-1"
        );
        assert_eq!(super::select_device(&devices, "ipad").unwrap().id, "BBBB-1");
        let ambiguous = super::select_device(&devices, "AAAA").unwrap_err();
        assert!(ambiguous.to_string().contains("ambiguous"), "{ambiguous}");
        assert_eq!(ambiguous.exit_code(), 5);
        let missing = super::select_device(&devices, "pixel").unwrap_err();
        assert_eq!(missing.exit_code(), 5);
    }

    // Staging is private CLI orchestration: exercise the same file-writing path
    // the worker host loads, without requiring a compiled DSO or native loader.
    fn staged_worker_content_identity_survives_reuse_and_pruning() {
        let directory = tempfile::tempdir().expect("worker staging directory");
        let canonical = directory.path().join("worker.bin");
        // These distinct byte strings collide under the previous 32-bit FNV hash.
        let first = [
            0x26, 0x0a, 0x53, 0x09, 0xc4, 0x9d, 0xde, 0x1a, 0xb9, 0x0b, 0xb6, 0x38,
        ];
        let second = [
            0x0a, 0x28, 0x0c, 0x76, 0x3f, 0xd7, 0x39, 0xa2, 0x6a, 0xae, 0xc6, 0x8e,
        ];
        std::fs::write(&canonical, first).expect("first build");
        let first_path =
            super::stage_worker_artifact(&canonical, &canonical, true).expect("stage first build");
        assert_eq!(
            std::fs::read(&first_path).expect("first staged bytes"),
            first
        );
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(123);
        std::fs::File::options()
            .write(true)
            .open(&first_path)
            .expect("staged file")
            .set_times(std::fs::FileTimes::new().set_modified(stamp))
            .expect("staged timestamp");
        let reused = super::stage_worker_artifact(&canonical, &canonical, true)
            .expect("reuse identical build");
        assert_eq!(reused, first_path);
        assert_eq!(
            std::fs::metadata(&reused)
                .expect("staged metadata")
                .modified()
                .expect("modified"),
            stamp
        );
        std::fs::write(&canonical, second).expect("second build");
        let second_path =
            super::stage_worker_artifact(&canonical, &canonical, true).expect("stage second build");
        assert_ne!(
            second_path, first_path,
            "different images must not reuse a loader path"
        );
        assert_eq!(
            std::fs::read(&second_path).expect("second staged bytes"),
            second
        );
        // Explicit removal also covers Windows, where a live mapped image may
        // prevent the best-effort pruning that already ran above.
        if first_path.exists() {
            std::fs::remove_file(&first_path).expect("remove old staging");
        }
        std::fs::write(&canonical, first).expect("return to first build");
        let returned = super::stage_worker_artifact(&canonical, &canonical, true)
            .expect("restage original image");
        assert_eq!(
            returned, first_path,
            "same content can safely reuse a cached loader identity"
        );
        assert_eq!(std::fs::read(returned).expect("restaged bytes"), first);
        assert_eq!(std::fs::read(canonical).expect("canonical remains"), first);
    }

    fn corrupt_staged_worker_is_refused_without_overwriting_a_loaded_path() {
        let directory = tempfile::tempdir().expect("worker staging directory");
        let canonical = directory.path().join("worker.bin");
        std::fs::write(&canonical, b"fresh image").expect("build bytes");
        let staged =
            super::stage_worker_artifact(&canonical, &canonical, true).expect("first staging");
        std::fs::write(&staged, b"incomplete staging").expect("corrupt staging fixture");
        let failure = super::stage_worker_artifact(&canonical, &canonical, true)
            .expect_err("corrupted identity must be refused");
        assert!(
            failure.to_string().contains("refusing to overwrite"),
            "{failure}"
        );
        assert_eq!(
            std::fs::read(&staged).expect("staged bytes"),
            b"incomplete staging"
        );
        assert_eq!(
            std::fs::read(&canonical).expect("build bytes remain"),
            b"fresh image"
        );
        std::fs::remove_file(&staged).expect("remove corrupt staging");
        let recovered = super::stage_worker_artifact(&canonical, &canonical, true)
            .expect("next staging after corruption removed");
        assert_eq!(
            std::fs::read(recovered).expect("recovered bytes"),
            b"fresh image"
        );
    }

    fn concurrent_identical_workers_publish_one_complete_immutable_snapshot() {
        let directory = tempfile::tempdir().expect("worker staging directory");
        let canonical = directory.path().join("worker.dll");
        let bytes = vec![0x5a; 64 * 1024];
        std::fs::write(&canonical, &bytes).expect("fresh worker bytes");
        let barrier = std::sync::Barrier::new(3);
        let published = std::sync::Barrier::new(3);
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(123);
        let staged = std::thread::scope(|scope| {
            let mut workers = Vec::new();
            for index in 0..3 {
                let canonical = &canonical;
                let bytes = &bytes;
                let barrier = &barrier;
                let published = &published;
                workers.push(scope.spawn(move || {
                    let staged = super::stage_worker_artifact_before_publish(
                        canonical,
                        canonical,
                        true,
                        |temporary| {
                            assert_eq!(
                                std::fs::read(temporary).expect("complete unpublished snapshot"),
                                *bytes
                            );
                            barrier.wait();
                            if index != 0 {
                                published.wait();
                            }
                        },
                    )
                    .expect("concurrent staging succeeds");
                    if index == 0 {
                        std::fs::File::options()
                            .write(true)
                            .open(&staged)
                            .expect("winning snapshot")
                            .set_times(std::fs::FileTimes::new().set_modified(stamp))
                            .expect("winning snapshot stamp");
                        published.wait();
                    }
                    staged
                }));
            }
            workers
                .into_iter()
                .map(|worker| worker.join().expect("staging worker joins"))
                .collect::<Vec<_>>()
        });
        assert!(staged.iter().all(|path| path == &staged[0]));
        assert_eq!(
            std::fs::read(&staged[0]).expect("published snapshot"),
            bytes
        );
        assert_eq!(
            std::fs::metadata(&staged[0])
                .expect("snapshot metadata")
                .modified()
                .expect("snapshot stamp"),
            stamp,
            "losing publishers never overwrite the winner"
        );
        assert_eq!(
            std::fs::read(&canonical).expect("canonical preserved"),
            bytes
        );
        assert_eq!(
            super::stage_worker_artifact(&canonical, &canonical, true).expect("next staging"),
            staged[0]
        );
    }

    #[test]
    fn run_contract() {
        crate::test_cases::run_cases(&[
            (
                "concurrent identical workers publish one complete immutable snapshot",
                concurrent_identical_workers_publish_one_complete_immutable_snapshot,
            ),
            (
                "corrupt staged worker is refused without overwriting a loaded path",
                corrupt_staged_worker_is_refused_without_overwriting_a_loaded_path,
            ),
            (
                "staged worker content identity survives reuse and pruning",
                staged_worker_content_identity_survives_reuse_and_pruning,
            ),
            ("env names match the runtime", env_names_match_the_runtime),
            (
                "the worker manifest is the one flui-hot-reload reads",
                the_worker_manifest_is_the_one_flui_hot_reload_reads,
            ),
            (
                "register associations sets the application variable",
                register_associations_sets_the_application_variable,
            ),
            (
                "a desktop run reads assets from the project",
                a_desktop_run_reads_assets_from_the_project,
            ),
            (
                "device selection prefers exact id then name then unique prefix",
                device_selection_prefers_exact_id_then_name_then_unique_prefix,
            ),
        ]);
    }

    /// A desktop run builds the binary plain `cargo run` would choose, and
    /// names it to every cargo command, so the one-instance check reads the
    /// build that runs: at a workspace root, the default member with the
    /// binary, as the application even where another default member depends
    /// on it, without the features that member alone asks of a shared
    /// dependency (plain `cargo run` there would turn them on); and the
    /// features the run turns on: an optimized `--agent` run's driver feature
    /// reaches the cargo command and the check alike, so an application whose
    /// `driver` brings the one-instance code runs.
    #[test]
    fn a_desktop_run_checks_what_it_builds() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let write = |path: &str, contents: &str| {
            let path = project.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent directory"))
                .expect("the directories");
            std::fs::write(path, contents).expect("a fixture file");
        };
        let manifest = |name: &str, rest: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}")
        };
        write(
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"bench\"]\n",
        );
        write(
            "app/Cargo.toml",
            &manifest(
                "app",
                "[dependencies]\nflui = { path = \"../flui\" }\n\
                 [package.metadata.flui.declares]\nschema = 3\nurl-schemes = [\"notes\"]\n",
            ),
        );
        write("app/src/main.rs", "fn main() {}\n");
        write(
            "bench/Cargo.toml",
            &manifest(
                "bench",
                "[dependencies]\napp = { path = \"../app\" }\n\
                 flui = { path = \"../flui\", features = [\"driver\"] }\n",
            ),
        );
        write("bench/src/lib.rs", "");
        write(
            "flui/Cargo.toml",
            &manifest(
                "flui",
                "[features]\ndriver = [\"flui-native/single-instance\"]\nrelease-max-level-info = []\n\
                 [dependencies]\nflui-native = { path = \"../flui-native\" }\n",
            ),
        );
        write("flui/src/lib.rs", "");
        write(
            "flui-native/Cargo.toml",
            &manifest("flui-native", "[features]\nsingle-instance = []\n"),
        );
        write("flui-native/src/lib.rs", "");

        let host = "x86_64-unknown-linux-gnu";
        let args = |build: &super::DesktopBuild, agent: Option<&crate::agent::Session>| {
            let mut cargo = std::process::Command::new("cargo");
            super::with_build(&mut cargo, build, agent);
            cargo
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<String>>()
        };
        let selected = super::run_selection(project.path()).expect("the binary cargo runs");
        let app_id = selected.package_id().repr.clone();
        let debug = super::desktop_build(&selected, false, None);
        assert_eq!(
            args(&debug, None),
            ["--package", app_id.as_str(), "--bin", "app"],
            "the run names the binary the check reads"
        );
        let plain = super::require_one_instance(
            project.path(),
            host,
            &selected.built_package(),
            &debug.features,
        )
        .expect_err("a run without the one-instance code");
        assert!(
            format!("{plain:?}").contains("single-instance"),
            "the application that runs is refused for its links: {plain:?}"
        );
        assert_eq!(
            args(&super::desktop_build(&selected, true, None), None),
            [
                "--package",
                app_id.as_str(),
                "--bin",
                "app",
                "--features",
                "flui/release-max-level-info"
            ],
            "a release run builds with the facade's release ceiling (ADR-0398 §2)"
        );

        let app = project.path().join("app");
        let session = crate::agent::Session::create(&app, None, None)
            .expect("an agent session")
            .with_driver_feature("flui/driver".to_owned());
        let selected = super::run_selection(&app).expect("the binary cargo runs");
        let agent = super::desktop_build(&selected, true, Some(&session));
        assert_eq!(
            args(&agent, Some(&session)),
            [
                "--package",
                app_id.as_str(),
                "--bin",
                "app",
                "--features",
                "flui/driver"
            ],
            "the run builds with the driver feature, and an agent's without the ceiling"
        );
        super::require_one_instance(&app, host, &selected.built_package(), &agent.features)
            .expect("the driver feature brings the one-instance code");
    }

    /// The crate whose features an optimized `--agent` run and a release run
    /// turn on is named by the package the run builds: at a root package
    /// that names `flui` itself and builds its default member `app`, which
    /// reaches `flui-app` under the key `ui`, the features are `ui/driver`
    /// and `ui/release-max-level-info`, keys of `app`'s.
    #[test]
    fn the_framework_key_is_named_by_the_package_the_run_builds() {
        let project = tempfile::tempdir().expect("a temporary directory");
        let write = |path: &str, contents: &str| {
            let path = project.path().join(path);
            std::fs::create_dir_all(path.parent().expect("a parent directory"))
                .expect("the directories");
            std::fs::write(path, contents).expect("a fixture file");
        };
        let manifest = |name: &str, rest: &str| {
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n{rest}")
        };
        write(
            "Cargo.toml",
            &manifest(
                "shell",
                "[workspace]\nmembers = [\"app\"]\ndefault-members = [\"app\"]\n\
                 [dependencies]\nflui = { path = \"flui\" }\n",
            ),
        );
        write("src/main.rs", "fn main() {}\n");
        write(
            "app/Cargo.toml",
            &manifest(
                "app",
                "[dependencies]\nui = { package = \"flui-app\", path = \"../flui-app\" }\n",
            ),
        );
        write("app/src/main.rs", "fn main() {}\n");
        for name in ["flui", "flui-app"] {
            write(
                &format!("{name}/Cargo.toml"),
                &manifest(name, "[features]\ndriver = []\n"),
            );
            write(&format!("{name}/src/lib.rs"), "");
        }
        let metadata =
            std::process::Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
                .current_dir(project.path())
                .args(["metadata", "--no-deps", "--format-version", "1"])
                .output()
                .expect("cargo metadata");
        assert!(metadata.status.success(), "{metadata:?}");
        let selected = super::run_selection(project.path()).expect("the binary cargo runs");
        assert!(
            super::metadata_identifies_project(
                &metadata.stdout,
                &project.path().join("Cargo.toml"),
                &selected.package_id().repr,
            )
            .expect("the project"),
            "a FLUI application"
        );
        assert_eq!(
            selected
                .framework()
                .feature(crate::agent::DRIVER_FEATURE)
                .as_deref(),
            Some("ui/driver")
        );
        assert_eq!(
            super::desktop_build(&selected, true, None).features,
            ["ui/release-max-level-info"]
        );
    }
}
