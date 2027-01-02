//! Run command for executing FLUI applications.
//!
//! Every hot-reload mode shares one development loop ([`dev_loop`]): a process restart, an image
//! session ([`image_session`]), a browser session and an Android session.
//!
//! A process restart watches `src/`, rebuilds beside the running app on a change and replaces it
//! with the executable the build wrote, when the build succeeded and changed it.
//!
//! The loop multiplexes four event sources — file changes, hot-keys from the
//! terminal (`r` reload, `R` restart, `c` clear, `h` help, `q` quit), Ctrl-C,
//! and the child exiting — and guarantees the child is stopped before the
//! command returns, whichever of them ends the session. In `--json` mode the
//! same loop narrates itself as `run.*` events and forwards the app's output
//! line by line as `run.app.log` so a tool driving `flui run` sees everything
//! on one machine-readable stream.

use crate::agent::browser::launch::{LaunchError, LaunchedBrowser};
use crate::agent::browser::relay::Relay;
use crate::agent::browser::{self, Dialect, PageOrigin};
use crate::agent::build_report::BuildReporter;
use crate::agent::reload_outcome::{OUTCOME_DEADLINE, OutcomeWatch, ReloadDisposition};

/// How long a build waits, before it is handed to the running host, for the host's agent to take
/// the run's subscription: a host still starting takes it within this.
const SUBSCRIBE_WAIT: Duration = Duration::from_secs(5);
use crate::agent::app_process::{AppProcesses, ProcessRecord};
use crate::agent::claim::Claim;
use crate::agent::explorer::Searches;
use crate::agent::supervisor::{ReloadRequest, RunEndpoint};
use crate::agent::{self, Session};
use crate::build::web_page::WebPage;
use crate::build::{BuilderContextBuilder, Platform, Profile, WebBuilder};
use crate::config::FluiConfig;
use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::Stop;
use crate::keys::KeyReader;
use crate::serve::DevServer;
use crate::ui;
use crate::watch::{SourceWatcher, canonical_or_given};
use console::style;
use flui_protocol::overlay::Diagnostics;
use flui_protocol::reload::{
    KeptBody, ProcessFallback, ReloadReason, ReloadReply, ReloadReport, ReloadTier, ViewsBehind,
};
use std::ffi::OsString;
use std::num::NonZeroU64;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use flui_foundation::sync::CrossThreadMutex;

pub(super) mod built_app;
mod dev_dylib;
mod exploring;
pub(crate) use dev_dylib::image_compile;
pub(super) use exploring::{brief, failure_told, not_built, not_explored, screen_defect};
mod app_output;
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
/// sources and rebuilds, then restarts or reloads the app, on change.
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
        for_model,
        build_overlay,
        heap,
        asks,
    } = options;
    if for_model {
        crate::interrupt::ends_with_its_input();
    }
    // `--profile release` is `--release` on every target and in every step below: one mode
    // decides the cargo profile, the ceiling, hot reload and the overlay (ADR-0398 §2).
    let release = crate::build::Profile::of_run(release, profile.as_deref())
        == crate::build::Profile::Release;
    let profile = profile.filter(|_| !release);
    let trail_unseen = if asks.trail && !agent {
        trail_unseen(release, profile.as_deref())?
    } else {
        None
    };
    let mode = if release { "release" } else { "debug" };
    ui::intro(style(" flui run ").on_green().black())?;
    ui::info(format!("Mode: {}", style(mode).cyan()))?;
    if let Some(why) = trail_unseen {
        ui::warning(why)?;
    }

    let selected = application_target()?;
    let heap_count = if heap {
        let feature = selected
            .framework()
            .heap_count(&selected.built_package().name);
        if feature.is_none() {
            ui::warning(
                "--heap needs a dependency on the `flui` facade (`heap-count` feature); \
                 heap bytes will not be counted",
            )?;
        }
        feature
    } else {
        None
    };
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    crate::config::sync_app_env_of_project_at(&root)?;

    let target = resolve_target(device.as_deref())?;
    ui::info(format!("Target device: {}", style(target.label()).cyan()))?;
    if asks.trail && target != Target::Host {
        ui::warning(
            "--trail prints on this desktop alone: on a device, ask the agent for `app trail`",
        )?;
    }
    // A run that rebuilds on saves serves its reloads too (ADR-0401 §2): a desktop application,
    // an Android device or a browser, with hot reload.
    let serves_reloads = hot_reload && !release && target.rebuilds_on_saves();
    let (agent, run_endpoint) = if agent {
        let (session, run_endpoint) = start_agent_session(
            &selected,
            &target,
            release,
            profile.as_deref(),
            serves_reloads,
            for_model,
        )?;
        (Some(session), run_endpoint)
    } else {
        (None, None)
    };
    ui::emit(
        "run.start",
        &serde_json::json!({ "device": target.id(), "mode": mode, "hot_reload": serves_reloads }),
    );

    if let Target::IosSimulator(udid) = &target {
        let result = super::ios::run(
            udid,
            release,
            profile.as_deref(),
            agent.as_ref(),
            heap_count.as_deref(),
        );
        ui::emit(
            "run.stop",
            &serde_json::json!({ "interrupted": matches!(result, Err(CliError::Interrupted)) }),
        );
        return result;
    }

    // The overlay is the agent's, which a build keeps only with debug assertions: `dev`'s.
    let build_overlay = build_overlay && !is_optimized(release, profile.as_deref());
    let result = run_session(
        selected,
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
            heap_count,
            asks,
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
    /// `--for-model`: `flui mcp` started the run, and holds the other end of its input.
    pub(crate) for_model: bool,
    /// `--no-build-overlay` turns this off: a debug run on this desktop shows
    /// each rebuild over the running app's windows (`overlay.show_build_status`).
    pub(crate) build_overlay: bool,
    /// `--heap`: enable FLUI's `heap-count` global allocator (ADR-0603 §3).
    pub(crate) heap: bool,
    /// What this desktop's application is started with.
    pub(crate) asks: AppAsks,
}

/// What `flui run` asks of the application it starts on this desktop, each a variable in its
/// environment.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct AppAsks {
    /// `--register-associations`: a development build on this desktop
    /// registers its URL schemes and file types with Windows as a release
    /// build does.
    pub(crate) register_associations: bool,
    /// `--trail`: the application prints which of its code runs (ADR-0496).
    pub(crate) trail: bool,
}

/// [`RunOptions`] once `--agent` has become a session.
struct SessionExtras {
    web: WebOptions,
    agent: Option<Session>,
    /// Where an agent asks this run for reloads, named in the session file (ADR-0401).
    run_endpoint: Option<RunEndpoint>,
    build_overlay: bool,
    heap_count: Option<String>,
    asks: AppAsks,
}

/// The part of `execute` whose outcome `run.stop` reports.
fn run_session(
    selected: crate::build::toolchain::cargo::CargoTarget,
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
        heap_count,
        asks,
    } = extras;
    if let Target::Android(device) = target {
        let mut strategy =
            AndroidSession::new(device.clone(), release, hot_reload, agent, heap_count)?;
        return dev_loop(&mut strategy, run_endpoint);
    }
    if let Target::Browser(browser) = target {
        let mut strategy =
            BrowserSession::new(browser.clone(), release, hot_reload, web, agent, heap_count)?;
        return dev_loop(&mut strategy, run_endpoint);
    }
    // The application runs on this desktop: refused before it is built when
    // it opens links or files a later launch could not hand to it. Its run
    // names the binary it builds, selected once: a hot-reload session keeps it.
    let root = std::env::current_dir().context("failed to resolve application directory")?;
    // A `[platforms]` table FLUI cannot honour is refused before anything is
    // built, whichever loop the run then takes.
    let floors = crate::config::project_floors(&root)?;
    let host = crate::build::DesktopBuilder::detect_host_target(&root)?;
    let build = desktop_build(&selected, release, agent.as_ref(), heap_count.as_deref());
    require_one_instance(&root, &host, &selected.built_package(), &build.features)?;
    if !hot_reload {
        return run_once(&build, release, profile, verbose, agent.as_ref(), asks);
    }
    // The desktops map images where ADR-0096 §2 holds (ADR-0394 §6); a development
    // dylib past a Windows DLL's export budget leaves the run on the static build
    // (ADR-0096 §4).
    let value = std::env::var_os(image_session::IMAGES_VARIABLE);
    let images = if image_session::builds_images(value.as_deref()) {
        image_session::image_project(&selected, &host)?
    } else {
        None
    };
    let (agent, build_report) = overlay_session(agent, build_overlay)?;
    if let Some((image_project, plan)) = images {
        ui::success("Hot reload enabled (the library reloads as an image)")?;
        let floor_env = floors.host_cargo_env();
        let mut strategy = image_session::ImageSession::new(
            image_project,
            plan,
            build,
            profile,
            verbose,
            agent,
            build_report,
            floor_env,
            asks,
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
        asks,
        staging: None,
        started: None,
        toolchain_libraries: std::cell::OnceCell::new(),
    };
    dev_loop(&mut strategy, run_endpoint)
}

/// The session a hot-reload run starts its app with, and the reporter that shows its builds
/// over the app's windows (`overlay.show_build_status`, ADR-0395), unless `--no-build-overlay`.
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

/// The thread that shows the run's builds in the app `session` reaches (`overlay.show_build_status`), or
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

/// The run endpoint where `flui mcp` asks this run for reloads (`app.reload`, ADR-0401) and, when
/// the run `watches_process` (an app on this desktop), for the app's process (`app.process`) and for
/// an exploration or a check of it (`app.explore`, `app.check`), named as `run` in `session`'s file; none, with a warning, when
/// it cannot start: the run goes on without it.
fn serve_reloads(session: &mut Session, watches_process: bool) -> CliResult<Option<RunEndpoint>> {
    let processes = watches_process.then(AppProcesses::default);
    let searches = watches_process.then(|| Searches {
        explores: exploring::explorer(),
        checks: super::check::checker(),
    });
    let token = session.credentials().token.clone();
    let endpoint = match RunEndpoint::start(token, processes.clone(), searches) {
        Ok(endpoint) => endpoint,
        Err(why) => {
            ui::warning(format!(
                "an agent cannot ask this run for reloads, the app's process, explorations or checks: {why}"
            ))?;
            return Ok(None);
        }
    };
    if let Err(why) = session.name_run(endpoint.address(), processes) {
        ui::warning(format!(
            "an agent cannot ask this run for reloads, the app's process, explorations or checks: {why}"
        ))?;
        return Ok(None);
    }
    Ok(Some(endpoint))
}

/// `build` to its end, or its drop once this process is asked to stop: the word may reach it alone, and
/// the build would hold it for minutes.
async fn until_ending<T>(
    build: impl Future<Output = crate::build::error::BuildResult<T>>,
) -> crate::build::error::BuildResult<T> {
    let mut build = std::pin::pin!(build);
    loop {
        if let Ok(built) = tokio::time::timeout(Duration::from_millis(50), build.as_mut()).await {
            return built;
        }
        if crate::interrupt::is_ending() {
            return Err(crate::build::error::BuildError::Other("stopped".to_owned()));
        }
    }
}

/// [`CliError::Interrupted`] once this process is asked to stop: between two steps on a device, each of
/// which may take minutes.
fn unless_ending() -> CliResult<()> {
    if crate::interrupt::is_ending() {
        return Err(CliError::Interrupted);
    }
    Ok(())
}

/// The project for this run, whose session file is to be `file`. A run a model asked for starts
/// nowhere another runs (`run.agent.taken`). A person's starts all the same, and where a model's holds
/// the project it takes it over as that one ends.
fn claim(file: &Path, for_model: bool) -> CliResult<Option<Claim>> {
    if !for_model {
        let claim = Claim::beside_others(file).and_then(|claim| {
            if claim.is_none() {
                Claim::follow(file)?;
            }
            Ok(claim)
        });
        return Ok(claim.unwrap_or_else(|why| {
            ui::debug(format!("a model's run may take this one's place: {why}"));
            None
        }));
    }
    let claim = Claim::alone(file).context("could not ask whether the project runs already")?;
    if claim.is_none() {
        ui::emit("run.agent.taken", &serde_json::json!({ "session": file }));
        return Err(CliError::Refused(
            "a `flui run --agent` of this project runs already".to_owned(),
        ));
    }
    Ok(claim)
}

/// What `--agent` needs before anything is built: this desktop, an iOS
/// Simulator, an Android device or a browser with a remote protocol of its
/// own, and an application. Then the session (endpoint, token, session file)
/// it will launch the app with; an Android app's endpoint is an abstract
/// socket that `adb forward` carries a loopback port to, a page's app's a
/// global this command reaches through the browser, and a simulator's app
/// binds the desktop's Unix socket, since it runs on the Mac's own file
/// system. A debug build serves the agent as it is; a profile
/// without debug assertions builds with the `driver` feature. A run that `serves_reloads` names its
/// run endpoint in the file before `run.agent.ready` reports it.
fn start_agent_session(
    selected: &crate::build::toolchain::cargo::CargoTarget,
    target: &Target,
    release: bool,
    profile: Option<&str>,
    serves_reloads: bool,
    for_model: bool,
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
    // The feature costs nothing where a profile keeps debug assertions.
    let driver_feature = if is_optimized(release, profile) {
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
    let target_dir = flui_driver::session::target_dir_override();
    let planned =
        agent::session_file_for_writing(&start, workspace.as_deref(), target_dir.as_deref());
    let claim = claim(&planned, for_model)?;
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
    }
    .with_claim(claim);
    if let Some(feature) = driver_feature {
        session = session.with_driver_feature(feature);
    }
    let file = session
        .file()
        .expect("BUG: every session `--agent` opens is listed")
        .to_owned();
    ui::success(format!(
        "Agent session: {} (`flui mcp` drives it, `flui inspect` shows it)",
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
        _ => {}
    }
    let run_endpoint = if serves_reloads {
        serve_reloads(&mut session, target.starts_its_own_process())?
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
    /// The name of the target `selection` names, which names the executable the build reports
    /// for it.
    binary: String,
    /// The features the build turns on beyond the package's defaults: those the target is not
    /// built without (`required-features`), then those of the run's mode
    /// ([`FrameworkDependency::mode_features`](crate::build::framework::FrameworkDependency::mode_features)):
    /// the agent's driver, or a release run's ceiling. The one-instance check and the reload
    /// library read the build by them.
    features: Vec<String>,
}

/// What a desktop run of `selected` builds, `release` or not, for `agent`.
/// `release` is the run's mode, which `execute` reads once
/// ([`Profile::of_run`](crate::build::Profile::of_run)).
fn desktop_build(
    selected: &crate::build::toolchain::cargo::CargoTarget,
    release: bool,
    agent: Option<&Session>,
    heap_count: Option<&str>,
) -> DesktopBuild {
    let mode = if release {
        crate::build::Profile::Release
    } else {
        crate::build::Profile::Debug
    };
    DesktopBuild {
        selection: selected.cargo_args(),
        binary: selected.name().to_owned(),
        features: selected
            .required_features()
            .iter()
            .cloned()
            .chain(
                selected
                    .framework()
                    .mode_features(mode, agent.and_then(Session::driver_feature)),
            )
            .chain(heap_count.map(str::to_owned))
            .collect(),
    }
}

/// Adds what the run builds to a `cargo` command: the binary and features of `build`.
fn with_build(cmd: &mut Command, build: &DesktopBuild) {
    cmd.args(&build.selection);
    for feature in &build.features {
        cmd.args(["--features", feature]);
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
) -> crate::build::error::BuildResult<crate::build::toolchain::cargo::CargoTarget> {
    select_unit(root, &crate::build::BuildUnit::DefaultBinary)
}

/// The binary of `unit` in the workspace at `root`, as `flui build` selects it.
fn select_unit(
    root: &Path,
    unit: &crate::build::BuildUnit,
) -> crate::build::error::BuildResult<crate::build::toolchain::cargo::CargoTarget> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| {
            crate::build::error::BuildError::Other(format!(
                "could not start the target selection runtime: {error}"
            ))
        })?
        .block_on(crate::build::toolchain::cargo::select_target(root, unit))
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
            .of_built(Some(package))
            .features(features),
        &[host],
    )?
    .require_one_instance(host)?;
    Ok(())
}

impl AppAsks {
    /// Asks it of the application `cmd` starts.
    fn hand_to(self, cmd: &mut Command) {
        if self.register_associations {
            cmd.env(env::REGISTER_ASSOCIATIONS, "1");
        }
        if self.trail {
            cmd.env(
                env::LOG_FILTER,
                trail_filter(std::env::var_os(env::LOG_FILTER)),
            );
        }
    }
}

/// Whether the build may have no debug assertions: cargo's `dev` profile is the one known to keep
/// them.
fn is_optimized(release: bool, profile: Option<&str>) -> bool {
    release || profile.is_some_and(|profile| profile != "dev")
}

/// Why `--trail` may print nothing in a run without an agent, whose `driver` feature keeps the lines of
/// the application in any build.
///
/// # Errors
///
/// It is a release run, whose ceiling (ADR-0398 §2) leaves every line out.
fn trail_unseen(release: bool, profile: Option<&str>) -> CliResult<Option<&'static str>> {
    if release {
        return Err(CliError::Usage(
            "--trail prints the lines of the app that ran, which a release build leaves out: run it \
             without --release, or with --agent"
                .into(),
        ));
    }
    Ok(is_optimized(release, profile).then_some(
        "--trail prints nothing where this profile turns debug assertions off: run it without \
         --profile, or with --agent",
    ))
}

/// The log filter that shows the trail and the marks beside what `asked` for, or beside what is worth
/// a person's eye where nobody asked for a filter: the application's own default is lost with the
/// variable set, and would bury the trail under the framework's DEBUG events. A target `asked` for
/// at some level keeps it.
fn trail_filter(asked: Option<OsString>) -> OsString {
    let mut filter = asked
        .filter(|asked| !asked.is_empty())
        .unwrap_or_else(|| "info,wgpu=warn".into());
    let named = filter.to_string_lossy().into_owned();
    for (target, level) in [("flui.trail", "debug"), ("flui.mark", "info")] {
        let is_named = named
            .split(',')
            .any(|directive| directive.split('=').next().map(str::trim) == Some(target));
        if !is_named {
            filter.push(format!(",{target}={level}"));
        }
    }
    filter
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
    /// Whether the run starts the app as a process of its own, whose exit and standard error it
    /// can watch (`app.process`): on this machine, not on a device, a simulator or in a page.
    const fn starts_its_own_process(&self) -> bool {
        matches!(self, Self::Host)
    }

    /// Whether a run on it can rebuild and reload the app on saves: everywhere but the iOS
    /// Simulator, whose run builds and launches the app once.
    const fn rebuilds_on_saves(&self) -> bool {
        !matches!(self, Self::IosSimulator(_))
    }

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
    asks: AppAsks,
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
    with_build(&mut cmd, build);
    if let Some(session) = agent {
        session.next_run().apply(&mut cmd);
    }
    asks.hand_to(&mut cmd);
    with_asset_root(&mut cmd, &root);

    ui::step("Building and running...")?;
    run_to_exit(
        cmd,
        "Failed to spawn application",
        crate::interrupt::listen(),
    )
}

/// Start `cmd`, whose process lives as long as the app, and wait for it: `run.app.start`, its
/// output, then `run.app.exit`, or `run.app.stop` once a raised `interrupted`
/// ([`crate::interrupt::listen`]) ended it.
pub(super) fn run_to_exit(cmd: Command, failure: &str, interrupted: &AtomicBool) -> CliResult<()> {
    // No `app.process`: this run ends with the app, and serves no run endpoint.
    let mut child = spawn_child(cmd, failure, None)?;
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
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: a signal that ended the app may come here later, and nothing says that none will"
                )]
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
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: std waits for a process without a limit or not at all"
        )]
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
    /// Set to `1` by `flui run --register-associations`: a development build
    /// registers its URL schemes and file types with Windows. The application
    /// reads it in `flui-app` (`runner::associations::REGISTER_ENV`), which
    /// the CLI does not link.
    pub(crate) const REGISTER_ASSOCIATIONS: &str = "FLUI_REGISTER_ASSOCIATIONS";
    /// The project root a desktop run reads its assets from (ADR-0384 §4).
    /// The desktop host reads it in `flui-native` (`assets::DEVELOPMENT_ROOT_VAR`),
    /// which the CLI does not link.
    pub(crate) const ASSET_ROOT: &str = "FLUI_ASSET_ROOT";
    /// The filter the application's log is set up with (`flui_log::setup_with_env_fallback`).
    pub(crate) const LOG_FILTER: &str = "RUST_LOG";
}

// ============================================================================
// Development loop
// ============================================================================

/// What the loop can be told to do by a key press.
///
/// [`KeyReader`] reads keys on Unix alone; the loop still matches every one, so there is one dev
/// loop, not two.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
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
    /// A client of the run endpoint asked for a reload (`app.reload`).
    Asked(ReloadRequest),
    Interrupted,
    ChildExited(ExitStatus),
    /// The watcher channel closed; nothing more will arrive.
    WatcherClosed,
}

/// What a reload came to, and why a strategy that placed its edit applied it at its tier.
#[derive(Debug)]
struct Reload {
    outcome: ReloadReply,
    /// Why the strategy placed the edit where it did; `None` for a strategy that places no
    /// edit, whose reason is what started the reload (`Cause::reason`).
    placed: Option<ReloadReason>,
    /// Why the strategy replaced the process after it handed the running app a build to apply in
    /// that process; `None` when it did not.
    fallback: Option<ProcessFallback>,
}

impl From<ReloadReply> for Reload {
    /// A reload whose reason is what started it.
    fn from(outcome: ReloadReply) -> Self {
        Self {
            outcome,
            placed: None,
            fallback: None,
        }
    }
}

impl Reload {
    /// `outcome`, placed for `reason`, or for what started it when the placement names none.
    fn placed(outcome: ReloadReply, reason: Option<ReloadReason>) -> Self {
        Self {
            outcome,
            placed: reason,
            fallback: None,
        }
    }

    /// The reload, which replaced the process because the running app did not apply the build
    /// it was handed: `fallback` says why.
    fn fell_back(mut self, fallback: ProcessFallback) -> Self {
        self.fallback = Some(fallback);
        self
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
/// (`app.reload`) and answers a client that asked for it with.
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
        if matches!(reloaded.outcome, ReloadReply::Failed(_)) {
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
    let interrupted = crate::interrupt::listen();
    let keys = KeyReader::start(HotKey::from_byte);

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
    keys: Option<&'a KeyReader<HotKey>>,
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
                let texts: Vec<String> = paths.iter().map(|path| ui::path(path)).collect();
                ui::emit("run.change", &serde_json::json!({ "paths": texts }));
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
                let is_cut_off = matches!(reloaded.outcome, ReloadReply::Failed(_))
                    && crate::interrupt::is_ending();
                let report = report_reload(reloaded, &Cause::Requested, started);
                // A build the end of the run cut off says nothing of the sources: the call is let go, and its
                // client is told that the run ended.
                if !is_cut_off {
                    request.answer(&report);
                }
            }
            LoopEvent::Key(HotKey::Clear) => {
                let _ = console::Term::stderr().clear_screen();
            }
            LoopEvent::Key(HotKey::Help) => print_key_legend(strategy)?,
        }
    }
}

/// Reports what a reload `started` at came to (`app.reload`), and prints its outcome, reason and
/// time (ADR-0393 §5): the report a client that asked for the reload is answered with.
fn report_reload(reload: Reload, cause: &Cause<'_>, started: Instant) -> ReloadReport {
    let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let reason = reload.placed.unwrap_or_else(|| cause.reason());
    let what = match &reload.outcome {
        ReloadReply::Applied { tier, .. } => match tier {
            ReloadTier::Reassemble => "Reassembled",
            ReloadTier::Restart => "Restarted",
            ReloadTier::ProcessRestart => "Process restarted",
            _ => "Applied",
        },
        ReloadReply::Unchanged => "Unchanged",
        ReloadReply::Failed(_) => "Build failed",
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
    if let ReloadReply::Applied { behind, .. } = &reload.outcome
        && let Some(warning) = describe_behind(behind)
    {
        let _ = ui::warning(warning);
    }
    if let ReloadReply::Applied { kept, .. } = &reload.outcome
        && let Some(warning) = describe_kept(kept)
    {
        let _ = ui::warning(warning);
    }
    let mut report = ReloadReport::new(reload.outcome, elapsed_ms).reason(reason);
    if let Some(fallback) = reload.fallback {
        report = report.fallback(fallback);
    }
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
    let texts: Vec<String> = watched.iter().map(|path| ui::path(path)).collect();
    ui::emit("run.watch", &serde_json::json!({ "paths": texts }));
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
        // It exited since it was last polled: its last lines are forwarded and its record learns
        // how, within the drain's bound.
        child.drain_output();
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

/// Whose build it is: a run that explores its app for a client builds beside its own reloads, and who reads
/// the events takes neither for the other.
#[derive(Debug, Clone)]
pub(super) enum BuildOf {
    Run,
    /// Ended by the word, once nobody waits for it.
    Exploration(Stop),
}

impl BuildOf {
    /// What ends it beside the user.
    fn stop(&self) -> Stop {
        match self {
            Self::Run => Stop::default(),
            Self::Exploration(stop) => stop.clone(),
        }
    }
}

/// Wrap a build of the run in `run.build.start` / `run.build.done` events and a timing line.
fn timed_build(build: impl FnOnce() -> bool) -> bool {
    timed_build_of(&BuildOf::Run, build)
}

/// [`timed_build`] of whoever it is `of`: an exploration's is told by `run.explore.build.*`.
fn timed_build_of(of: &BuildOf, build: impl FnOnce() -> bool) -> bool {
    let (start, done, built) = match of {
        BuildOf::Run => ("run.build.start", "run.build.done", "Built"),
        BuildOf::Exploration(_) => (
            "run.explore.build.start",
            "run.explore.build.done",
            "Built to explore",
        ),
    };
    ui::emit(start, &serde_json::json!({}));
    let started = Instant::now();
    let ok = build();
    let seconds = started.elapsed().as_secs_f64();
    ui::emit(done, &serde_json::json!({ "ok": ok, "seconds": seconds }));
    if ok {
        let _ = ui::success(format!("{built} in {seconds:.1}s"));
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
///   lost to a human-only channel. In human mode both are inherited, except a
///   standard error the run keeps for `app.process`, which is piped and written
///   on as it arrives ([`app_output`]).
/// - With `processes`, the new process becomes the current one there: its
///   standard error's lines and, once it is reaped, its exit.
fn spawn_child(
    mut cmd: Command,
    context: &str,
    processes: Option<&AppProcesses>,
) -> CliResult<AppChild> {
    let json = ui::is_json();
    cmd.stdin(Stdio::null());
    cmd.stdout(if json {
        Stdio::piped()
    } else {
        Stdio::inherit()
    });
    cmd.stderr(if json || processes.is_some() {
        Stdio::piped()
    } else {
        Stdio::inherit()
    });
    let mut process = cmd.spawn().context(context)?;
    let record = processes.map(AppProcesses::started);
    let mut forwarders = Vec::new();
    if let Some(stdout) = process.stdout.take() {
        let sinks = app_output::Sinks { json, record: None };
        forwarders.extend(app_output::forward("stdout", stdout, sinks));
    }
    if let Some(stderr) = process.stderr.take() {
        let sinks = app_output::Sinks {
            json,
            record: record.clone(),
        };
        forwarders.extend(app_output::forward("stderr", stderr, sinks));
    }
    let process = Arc::new(CrossThreadMutex::new(process));
    if let Some(record) = &record {
        watch_exit(Arc::clone(&process), record.clone());
    }
    Ok(AppChild {
        process,
        forwarders,
        record,
    })
}

/// How often [`watch_exit`] asks whether the app has exited.
const EXIT_POLL: Duration = Duration::from_millis(50);

/// Records the app's exit in `record` as soon as it happens, on a thread of its own: the run's
/// loop reaps the app only between its own steps, and a build can hold it for minutes while
/// `app.process` is asked how the app is doing. The thread asks without blocking, so the loop
/// can still kill or reap the process; it ends with the process, or with the run.
fn watch_exit(process: Arc<CrossThreadMutex<Child>>, record: ProcessRecord) {
    let watcher = std::thread::Builder::new()
        .name("flui-app-exit".to_owned())
        .spawn(move || {
            loop {
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: a wait inside the process's lock would keep the run from ending it"
                )]
                std::thread::sleep(EXIT_POLL);
                let reaped = process.lock().try_wait();
                match reaped {
                    Ok(Some(status)) => break record.exited(status, Instant::now()),
                    Ok(None) => {}
                    Err(_) => break,
                }
            }
        });
    // Without the thread the loop's reap still records the exit (`AppChild::drain_output`).
    drop(watcher);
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
    /// Shared with the thread that watches it exit for `app.process` ([`watch_exit`]).
    process: Arc<CrossThreadMutex<Child>>,
    forwarders: Vec<std::thread::JoinHandle<()>>,
    /// Where the run keeps this process's state for `app.process`, when it keeps one.
    record: Option<ProcessRecord>,
}

impl AppChild {
    /// Wait, at most [`OUTPUT_DRAIN_TIMEOUT`], until every forwarder has
    /// emitted the last line of its stream, then record the exit of a process
    /// that was reaped. Call it after the process is reaped and before
    /// reporting that it exited.
    fn drain_output(&mut self) {
        drain_forwarders(&mut self.forwarders, OUTPUT_DRAIN_TIMEOUT);
        // `try_wait` answers a reaped process's status again.
        if let (Some(record), Ok(Some(status))) = (&self.record, self.try_wait()) {
            record.exited(status, Instant::now());
        }
    }

    /// The process's exit status, once it has exited; see [`Child::try_wait`].
    fn try_wait(&self) -> std::io::Result<Option<ExitStatus>> {
        self.process.lock().try_wait()
    }

    /// Kills the process; see [`Child::kill`].
    fn kill(&self) -> std::io::Result<()> {
        self.process.lock().kill()
    }

    /// The process's identifier.
    fn id(&self) -> u32 {
        self.process.lock().id()
    }
}

/// Join the forwarders that finish within `timeout`; the rest stay detached.
fn drain_forwarders(forwarders: &mut Vec<std::thread::JoinHandle<()>>, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    while forwarders.iter().any(|handle| !handle.is_finished()) && Instant::now() < deadline {
        #[expect(
            clippy::disallowed_methods,
            reason = "ADR-0634: std joins a thread without a limit or not at all"
        )]
        std::thread::sleep(Duration::from_millis(5));
    }
    for handle in std::mem::take(forwarders) {
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

/// Wait for a child process to exit, with a timeout to prevent infinite blocking.
///
/// If the child does not exit within `timeout`, it is left running. The caller
/// should have already called `child.kill()` before invoking this.
fn wait_with_timeout(child: &AppChild, timeout: Duration) {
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
                #[expect(
                    clippy::disallowed_methods,
                    reason = "ADR-0634: std waits for a process without a limit or not at all"
                )]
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
    heap_count: Option<String>,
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
    fn reloaded(&self) -> ReloadReply {
        if self.built {
            ReloadReply::applied(ReloadTier::ProcessRestart)
        } else {
            ReloadReply::Failed(Diagnostics::new())
        }
    }

    fn new(
        browser: Browser,
        release: bool,
        hot_reload: bool,
        options: WebOptions,
        agent: Option<Session>,
        heap_count: Option<String>,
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
            heap_count,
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
        let origin = PageOrigin::of(url).ok_or_else(|| CliError::Unsupported {
            what: format!("`flui run --agent` for a page at {url}"),
            reason: "the agent knows its page by an http or https origin".into(),
        })?;
        link.open(
            &browser::preload(&origin, &session.next_run().values()),
            url,
        )
        .context("open the app in the browser")?;
        let agent::Endpoint::Local(endpoint) = &session.credentials().endpoint else {
            return Err(CliError::Unsupported {
                what: "a page's agent behind a forwarded endpoint".into(),
                reason: "a page's session serves a local endpoint".into(),
            });
        };
        let relay = Relay::start(link, endpoint, session.app_endpoint().to_owned(), &origin)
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
            .heap_count(self.heap_count.clone())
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
        builder.validate_environment()?;
        std::fs::create_dir_all(&ctx.output_dir)?;
        let ok = timed_build(|| {
            let result = self
                .runtime
                .block_on(until_ending(builder.build_rust(&ctx)))
                .and_then(|artifacts| {
                    self.runtime
                        .block_on(until_ending(builder.build_platform(&ctx, &artifacts)))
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
            &serde_json::json!({ "url": url, "dir": ui::path(server.root()) }),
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
    heap_count: Option<String>,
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
        heap_count: Option<String>,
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
            heap_count,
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
        use crate::build::android::{AndroidBuilder, PackageFormats};
        // The package takes its languages from `flui.toml` at each build, and
        // the library must be compiled with the same ones.
        crate::config::sync_app_env_of_project_at(&self.root)?;
        let native_abis = self.adb_ok(
            &["shell", "getprop", "ro.product.cpu.abilist"],
            Duration::from_secs(10),
        )?;
        let native_abis = String::from_utf8_lossy(&native_abis.stdout);
        let abi = native_abis
            .trim()
            .split(',')
            .map(str::trim)
            .find(|abi| crate::build::android::ABIS.contains(abi))
            .ok_or_else(|| CliError::Unsupported {
                what: format!("Android device {}", self.device.serial),
                reason: format!("no supported native ABI in {native_abis:?}"),
            })?;
        ui::debug(format!(
            "Android device {}: building native ABI {abi}",
            self.device.serial
        ));
        let builder = AndroidBuilder::new(&self.root)?;
        builder.validate_environment(
            &[abi.to_owned()],
            if self.release {
                Profile::Release
            } else {
                Profile::Debug
            },
            PackageFormats::Apk,
        )?;
        let floors = crate::config::project_floors(&self.root)?;
        let driver_feature = self
            .agent
            .as_ref()
            .and_then(Session::driver_feature)
            .map(str::to_owned);
        let ctx = BuilderContextBuilder::new(self.root.clone())
            .floors(floors)
            .agent_driver(driver_feature)
            .heap_count(self.heap_count.clone())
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
                .block_on(until_ending(builder.build_rust(&ctx)))
                .and_then(|artifacts| {
                    self.runtime.block_on(until_ending(builder.build_platform(
                        &ctx,
                        &artifacts,
                        PackageFormats::Apk,
                    )))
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
        unless_ending()?;
        ui::step(format!("Installing on {}...", self.device.name))?;
        self.adb_ok(
            &["install", "-r", &apk.display().to_string()],
            Duration::from_secs(300),
        )?;
        ui::emit(
            "run.android.install",
            &serde_json::json!({ "serial": self.device.serial, "apk": apk }),
        );
        unless_ending()?;
        // A previous instance would keep the old library mapped.
        force_stop(self.adb(), &self.package, FORCE_STOP_TIMEOUT);
        let component = format!("{}/{ANDROID_ACTIVITY}", self.package);
        let launch = self.agent.as_ref().map(Session::next_run);
        let mut start = vec!["shell", "am", "start", "-W", "-n", &component];
        if let Some(launch) = &launch {
            start.extend(launch.intent_extras());
        }
        self.adb_ok(&start, Duration::from_secs(60))?;
        let pid = self.wait_for_pid()?;
        ui::emit(
            "run.android.start",
            &serde_json::json!({ "package": self.package, "pid": pid }),
        );
        let mut logcat = self.adb();
        logcat.args(["logcat", "--pid", &pid, "-v", "brief"]);
        let child = spawn_child(logcat, "attach logcat", None)?;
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
            #[expect(
                clippy::disallowed_methods,
                reason = "ADR-0634: adb tells nobody that an app has a process"
            )]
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
            return Ok(Reload::from(ReloadReply::Failed(Diagnostics::new())));
        };
        *child = Some(self.install_and_start(&apk)?);
        Ok(Reload::from(ReloadReply::applied(
            ReloadTier::ProcessRestart,
        )))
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

/// Whether `flui run` hears what the running app did with each image build (ADR-0393 §5).
enum Outcomes {
    /// The running app's `app.reloaded` events, from its start.
    Watching(OutcomeWatch),
    /// No app runs yet, the run has no session, or the app's agent did not answer: its builds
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
    /// [`OUTCOME_DEADLINE`] for it; `None` when the app's outcomes are not watched, and its
    /// build is taken as handed. A watch that ended meanwhile (the app exited, its agent went)
    /// restarts the process.
    fn settle(&mut self, version: placement::Version) -> Option<ReloadDisposition> {
        let Self::Watching(watch) = self else {
            return None;
        };
        let revision =
            NonZeroU64::new(version.revision).expect("BUG: the placer mints revisions from 1");
        Some(
            match watch.wait_for(revision, Instant::now() + OUTCOME_DEADLINE) {
                Ok(answer) => ReloadDisposition::of(answer.as_ref()),
                Err(why) => {
                    *self = Self::Unavailable;
                    ReloadDisposition::RestartProcess(ProcessFallback::AgentGone { message: why })
                }
            },
        )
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
         `flui drive app reload --at-least restart`): {views}"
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

/// The image manifest `flui_hot_reload::BuildManifest` reads, written here
/// with a struct of the CLI's own because the CLI is published without that package;
/// `the_image_manifest_is_the_one_flui_hot_reload_reads` holds the two to one format.
#[derive(serde::Serialize)]
struct BuildManifest<'a> {
    path: &'a Path,
    layout: u64,
    revision: u64,
}

/// Write the build manifest `manifest`, naming the staged file `load_path` and the version
/// minted for it. Written whole beside its place and renamed into it, so the app never reads
/// half of it.
///
/// The rename is `std::fs::rename`: on Windows it replaces a file another process has open, as
/// the app has this one while it reads or stamps it. `tempfile`'s `persist` stops at
/// `MoveFileExW`, which refuses that with "Access is denied".
fn write_build_manifest(
    manifest: &Path,
    load_path: &Path,
    version: placement::Version,
) -> CliResult<()> {
    let dir = manifest.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir).context("failed to create the build manifest's directory")?;
    let json = serde_json::to_vec(&BuildManifest {
        path: load_path,
        layout: version.layout,
        revision: version.revision,
    })
    .context("the staged build's path is not UTF-8")?;
    let written = manifest.with_added_extension("next");
    std::fs::write(&written, json).context("failed to write the build manifest")?;
    std::fs::rename(&written, manifest)
        .with_context(|| format!("failed to replace {}", manifest.display()))?;
    Ok(())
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

/// The binary of the FLUI application in the working directory, which every cargo command of the
/// run names: the one `cargo run` builds there ([`run_selection`]), which at a workspace root
/// that is a package itself is a default member's. Its dependencies say whether it is a FLUI app
/// and which crate carries the build switches
/// ([`CargoTarget::framework`](crate::build::toolchain::cargo::CargoTarget::framework)).
fn application_target() -> CliResult<crate::build::toolchain::cargo::CargoTarget> {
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

    Ok(selected)
}

/// Execute scene-only hot-reload mode for Android.
///
/// Watches the scene crate's `src/` directory for changes and rebuilds/pushes
/// the scene plugin `.so` to the device without restarting the app.
/// A host app that installs `flui_hot_reload::ScenePluginHook` with
/// `AppConfig::dev_scene` detects the new `.so` via mtime polling and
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
        "The app loads the plugin only if it installs `flui_hot_reload::ScenePluginHook`          with `AppConfig::dev_scene`",
    )?;

    let builder = AndroidBuilder::new(&workspace_root)?;

    let lib_name = "libflui_scene.so";

    // Initial build + push
    ui::step("Building scene plugin...")?;
    let start = Instant::now();

    let rt = tokio::runtime::Runtime::new()?;
    let so_path =
        rt.block_on(builder.build_scene_plugin(target, scene_crate, api_level, release))?;

    ui::success(format!(
        "Built in {:.2}s: {}",
        start.elapsed().as_secs_f64(),
        style(so_path.display()).dim()
    ))?;

    ui::step(format!("Pushing to {}...", device.name))?;
    rt.block_on(builder.push_scene_plugin(&adb, &device.serial, &so_path, &package, lib_name))?;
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

    let interrupted = crate::interrupt::listen();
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
    #[cfg(unix)]
    use flui_foundation::testing::eventually;

    /// Stopping a running app kills it and reaps it before the stop returns; an app that already
    /// ended is not stopped again.
    #[cfg(unix)]
    #[test]
    fn stopping_a_running_app_kills_and_reaps_it() {
        let mut command = std::process::Command::new("sleep");
        command.arg("30");
        let mut child = super::spawn_child(command, "sleep starts", None).expect("sleep starts");
        assert!(
            super::stop_child(Some(&mut child)),
            "a running app is stopped"
        );
        assert!(
            matches!(child.try_wait(), Ok(Some(_))),
            "and reaped before the stop returns"
        );
        assert!(!super::stop_child(Some(&mut child)));
    }

    /// The watcher records the exit of a process that nothing else reaps, as while a rebuild
    /// runs.
    #[cfg(unix)]
    #[test]
    fn the_exit_watcher_records_a_process_nothing_else_reaps() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};

        use flui_foundation::sync::CrossThreadMutex;

        use crate::agent::app_process::AppProcesses;

        let child = std::process::Command::new("sh")
            .args(["-c", "exit 3"])
            .spawn()
            .expect("sh starts");
        let record = AppProcesses::default().started();
        record.output_closed();
        super::watch_exit(Arc::new(CrossThreadMutex::new(child)), record.clone());
        eventually(
            "the watcher records the exit",
            Duration::from_secs(10),
            || (!record.state(Instant::now()).running).then_some(()),
        );
        assert_eq!(record.state(Instant::now()).code, Some(3));
    }

    /// Only an app on this machine is a process of the run's own, whose end `app.process` reads.
    #[test]
    fn only_an_app_on_this_machine_is_a_process_the_run_watches() {
        use super::{AndroidDevice, Browser, Target};

        assert!(Target::Host.starts_its_own_process());
        let others = [
            Target::IosSimulator("udid".to_owned()),
            Target::Browser(Browser {
                id: "chrome".to_owned(),
                name: "Chrome".to_owned(),
                launch: std::path::PathBuf::from("chrome"),
            }),
            Target::Android(AndroidDevice {
                serial: "emulator-5554".to_owned(),
                name: "Pixel".to_owned(),
            }),
        ];
        for target in others {
            assert!(!target.starts_its_own_process(), "{}", target.label());
        }
    }

    /// The views a reassemble left behind are named in the order the app gave them, with how many
    /// A watch that ended before the app reported an outcome restarts the process for the
    /// connection's end, and the outcomes are no longer watched: the next build is taken as
    /// handed. Fails if a watch that ended reads as an unknown outcome or keeps waiting.
    #[test]
    fn an_ended_watch_restarts_the_process_for_the_agents_connection() {
        use flui_protocol::reload::ProcessFallback;

        use crate::agent::reload_outcome::{OutcomeWatch, ReloadDisposition};

        let mut outcomes = super::Outcomes::Watching(OutcomeWatch::ended("the app exited"));
        let version = super::placement::Version {
            layout: 1,
            revision: 2,
        };
        assert_eq!(
            outcomes.settle(version),
            Some(ReloadDisposition::RestartProcess(
                ProcessFallback::AgentGone {
                    message: "the app exited".to_owned()
                }
            ))
        );
        assert!(matches!(outcomes, super::Outcomes::Unavailable));
        assert_eq!(
            outcomes.settle(version),
            None,
            "the next build is taken as handed"
        );
    }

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
                 `flui drive app reload --at-least restart`): \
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
            super::Reload::from(super::ReloadReply::reassembled(two.clone())),
            &super::Cause::Requested,
            std::time::Instant::now(),
        );
        assert_eq!(report.outcome, super::ReloadReply::reassembled(two));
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
        let outcome = super::ReloadReply::applied(super::ReloadTier::Reassemble).kept(kept);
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

    /// A reload's reason names what its placement found, a file by its path relative to the run
    /// with `/` between its components, and a reload its placement names nothing for by what
    /// started it: a save by its first file, a key or a call as asked for. A placement of bodies
    /// names the first Rust source the save named, and none for a save of no source. Fails if a
    /// placement's reason is mapped to another kind, a body-only edit names a file that is not a
    /// source, or the loop reports the cause over the placement.
    #[test]
    fn a_reload_is_reported_by_its_placement_or_its_cause() {
        use super::placement::{Placement, Reason, Tier};
        use super::{Cause, Reload, ReloadReason, ReloadReply, placed_reason, report_reload};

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
        let placed = Reload::placed(ReloadReply::Unchanged, Some(ReloadReason::NotRunning));
        assert_eq!(
            report_reload(placed, &Cause::Saved(&saved), started).reason,
            Some(ReloadReason::NotRunning),
            "the placement's reason is the report's"
        );
        assert_eq!(
            report_reload(
                Reload::from(ReloadReply::Unchanged),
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

    /// The env-var names are duplicated from `flui-hot-reload` so the CLI
    /// does not link the framework; this is the only place that proves they
    /// still agree.
    #[test]
    fn env_names_match_the_runtime() {
        assert_eq!(env::HOT_RELOAD, flui_hot_reload::env::HOT_RELOAD);
    }

    /// The manifest is written by a struct of the CLI's own, since the CLI
    /// does not link the framework; this is the only place that proves
    /// `flui_hot_reload::BuildManifest` reads what it writes, and that each
    /// staged build gets a revision of its own; a reassemble keeps the layout.
    #[test]
    fn the_image_manifest_is_the_one_flui_hot_reload_reads() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let manifest_path = temp.path().join("image.json");
        let staged = temp.path().join("libapp-image-1.so");
        let mut placer = super::placement::Placer::new(super::placement::Shapes::default());
        for revision in 1..=2 {
            let version = placer
                .stage(placer.place(super::placement::Shapes::default(), &[], None))
                .expect("a version");
            super::write_build_manifest(&manifest_path, &staged, version)
                .expect("the manifest is written");
            let manifest = flui_hot_reload::BuildManifest::read_file(&manifest_path)
                .expect("the runtime reads the CLI's manifest")
                .expect("the manifest is where the CLI wrote it");
            assert_eq!(manifest.path(), staged);
            let version = manifest.version().expect("the CLI mints no zero");
            assert_eq!(
                (version.layout.get(), version.revision.get()),
                (1, revision)
            );
        }
    }

    /// The app reads and stamps the manifest while the CLI writes the next one. On Windows a
    /// plain `MoveFileExW` refuses to replace a file that is open, so the nightly Windows job
    /// runs this test.
    #[test]
    fn a_manifest_an_app_is_reading_is_replaced() {
        use std::io::Read as _;

        let temp = tempfile::tempdir().expect("fixture dir");
        let manifest_path = temp.path().join("image.json");
        let staged = temp.path().join("libapp-image-1.so");
        let mut placer = super::placement::Placer::new(super::placement::Shapes::default());
        let mut write = || {
            let version = placer
                .stage(placer.place(super::placement::Shapes::default(), &[], None))
                .expect("a version");
            super::write_build_manifest(&manifest_path, &staged, version)
        };
        write().expect("the first manifest is written");
        let first = std::fs::read(&manifest_path).expect("the first manifest");

        let mut reading = std::fs::File::open(&manifest_path).expect("the app opens it");
        write().expect("the manifest is replaced while it is open");

        let mut read = Vec::new();
        reading.read_to_end(&mut read).expect("the app reads on");
        assert_eq!(read, first, "the open file is still the first manifest");
        let manifest = flui_hot_reload::BuildManifest::read_file(&manifest_path)
            .expect("the manifest is readable")
            .expect("the manifest is where the CLI wrote it");
        let version = manifest.version().expect("the CLI mints no zero");
        assert_eq!(version.revision.get(), 2, "the next read is the second one");
    }

    /// Each thing a run asks of the application is a variable in its environment, and what it was
    /// not asked is none. The trail is shown beside the filter a person set.
    #[test]
    fn what_a_run_asks_of_the_application_is_in_its_environment() {
        use std::ffi::{OsStr, OsString};

        let asked = |asks: super::AppAsks| {
            let mut cmd = std::process::Command::new("cargo");
            asks.hand_to(&mut cmd);
            let envs = cmd.get_envs();
            envs.map(|(name, value)| (name.to_owned(), value.map(OsStr::to_os_string)))
                .collect::<Vec<_>>()
        };
        assert_eq!(asked(super::AppAsks::default()), []);
        let registers = super::AppAsks {
            register_associations: true,
            ..super::AppAsks::default()
        };
        assert_eq!(
            asked(registers),
            [(env::REGISTER_ASSOCIATIONS.into(), Some("1".into()))]
        );
        let trail = super::AppAsks {
            trail: true,
            ..super::AppAsks::default()
        };
        let filter = super::trail_filter(std::env::var_os("RUST_LOG"));
        assert_eq!(asked(trail), [("RUST_LOG".into(), Some(filter))]);

        let filter = |asked: Option<&str>| super::trail_filter(asked.map(OsString::from));
        let shown = "info,wgpu=warn,flui.trail=debug,flui.mark=info";
        assert_eq!(filter(None), shown);
        assert_eq!(filter(Some("")), shown);
        assert_eq!(
            filter(Some("warn,notes=debug")),
            "warn,notes=debug,flui.trail=debug,flui.mark=info"
        );
        // What a person asked of the trail itself stays.
        assert_eq!(
            filter(Some("warn, flui.trail=trace")),
            "warn, flui.trail=trace,flui.mark=info"
        );
    }

    /// `--trail` is refused where the build surely prints none of it, and said to be doubtful where a
    /// profile of the project's own may turn debug assertions off.
    #[test]
    fn a_trail_no_build_prints_is_told_before_the_build() {
        assert!(super::trail_unseen(true, None).is_err());
        assert_eq!(super::trail_unseen(false, None).ok(), Some(None));
        assert_eq!(super::trail_unseen(false, Some("dev")).ok(), Some(None));
        for profile in ["bench", "profiling"] {
            let told = super::trail_unseen(false, Some(profile)).expect("it runs");
            assert!(
                told.is_some_and(|why| why.contains("--profile")),
                "{profile}"
            );
        }
    }

    /// A desktop run names the project's root, absolute, as the directory the
    /// application reads its assets from (ADR-0384 §4), from the project's
    /// root or a directory under it, and outside a project names none.
    #[test]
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

    #[test]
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

    /// A binary that names `required-features` is built with them on, and cargo takes the command:
    /// with the target alone it refuses ("requires the features").
    #[test]
    fn a_run_turns_on_the_features_its_target_requires() {
        let project = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir_all(project.path().join("src")).expect("the directories");
        std::fs::write(
            project.path().join("Cargo.toml"),
            "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             [workspace]\n[features]\nmaps = []\nsync = []\n\
             [[bin]]\nname = \"app\"\npath = \"src/main.rs\"\n\
             required-features = [\"maps\", \"sync\"]\n",
        )
        .expect("the manifest");
        std::fs::write(
            project.path().join("src/main.rs"),
            "#[cfg(all(feature = \"maps\", feature = \"sync\"))]\nfn main() {}\n",
        )
        .expect("the binary");
        let selected = super::run_selection(project.path()).expect("the binary cargo runs");
        let build = super::desktop_build(&selected, false, None, None);
        assert_eq!(build.features, ["maps", "sync"]);
        let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
        let mut check = std::process::Command::new(cargo);
        check
            .current_dir(project.path())
            .env("CARGO_NET_OFFLINE", "true")
            .arg("check");
        super::with_build(&mut check, &build);
        let output = check.output().expect("cargo check");
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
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
        let args = |build: &super::DesktopBuild| {
            let mut cargo = std::process::Command::new("cargo");
            super::with_build(&mut cargo, build);
            cargo
                .get_args()
                .map(|arg| arg.to_string_lossy().into_owned())
                .collect::<Vec<String>>()
        };
        let selected = super::run_selection(project.path()).expect("the binary cargo runs");
        let app_id = selected.package_id().repr.clone();
        let debug = super::desktop_build(&selected, false, None, None);
        assert_eq!(
            args(&debug),
            ["--package", app_id.as_str(), "--bin", "app"],
            "the run names the binary the check reads"
        );
        let heap = super::desktop_build(&selected, false, None, Some("flui/heap-count"));
        assert_eq!(
            args(&heap),
            [
                "--package",
                app_id.as_str(),
                "--bin",
                "app",
                "--features",
                "flui/heap-count",
            ],
            "`flui run --heap` forwards the facade's heap-count feature"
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
            args(&super::desktop_build(&selected, true, None, None)),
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
        let agent = super::desktop_build(&selected, true, Some(&session), None);
        assert_eq!(
            args(&agent),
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
            super::desktop_build(&selected, true, None, None).features,
            ["ui/release-max-level-info"]
        );
    }
}
