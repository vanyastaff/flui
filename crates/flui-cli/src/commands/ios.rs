//! Native simulator selection and one-shot application launch.
use crate::agent::Session;
use crate::build::{AppBundle, BuildUnit, BuilderContextBuilder, IosBuilder, Platform, Profile};
use crate::error::{CliError, CliResult, ResultExt};
use crate::proc;
use std::{io, path::Path, process::Command, time::Duration};

fn invalid(message: impl Into<String>) -> CliError {
    CliError::Missing(message.into())
}
/// Run a simulator tool to completion within `limit`, returning its stdout.
///
/// The deadline covers the pipe drain too: a grandchild that inherited the
/// pipe (CoreSimulator services do) cannot hold the CLI past `limit`.
fn tool(program: &str, args: &[&str], limit: Duration) -> CliResult<Vec<u8>> {
    let output = match proc::output_with_timeout(Command::new(program).args(args), limit) {
        Ok(output) => output,
        Err(error) if error.kind() == io::ErrorKind::TimedOut => {
            return Err(invalid(format!("{program} {} timed out", args.join(" "))));
        }
        Err(error) => return Err(error).context("start simulator tool"),
    };
    if !output.status.success() {
        return Err(invalid(format!(
            "{program} {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr)
        )));
    }
    Ok(output.stdout)
}
fn simctl(args: &[&str], limit: Duration) -> CliResult<Vec<u8>> {
    let mut all = vec!["simctl"];
    all.extend_from_slice(args);
    tool("xcrun", &all, limit)
}
#[derive(Debug)]
pub(super) struct Simulator {
    pub(super) udid: String,
    pub(super) triple: String,
    version: String,
}
fn selection(json: &serde_json::Value, udid: &str) -> CliResult<(String, bool)> {
    let runtimes = json["runtimes"]
        .as_array()
        .ok_or_else(|| invalid("simctl returned no runtimes"))?;
    let devices = json["devices"]
        .as_object()
        .ok_or_else(|| invalid("simctl returned no devices"))?;
    let mut matches = Vec::new();
    for (runtime_id, entries) in devices {
        if !runtime_id.starts_with("com.apple.CoreSimulator.SimRuntime.iOS-") {
            continue;
        }
        let Some(runtime) = runtimes
            .iter()
            .find(|runtime| runtime["identifier"] == *runtime_id && runtime["isAvailable"] == true)
        else {
            continue;
        };
        for device in entries
            .as_array()
            .ok_or_else(|| invalid("invalid simulator list"))?
        {
            if device["udid"] == udid && device["isAvailable"] == true {
                let version = runtime["version"]
                    .as_str()
                    .ok_or_else(|| invalid("simulator runtime has no version"))?;
                numeric_version(version)?;
                matches.push((version.to_owned(), device["state"] == "Booted"));
            }
        }
    }
    if matches.len() != 1 {
        return Err(invalid(format!(
            "select an exact available iOS simulator UDID; {udid} matched {} devices",
            matches.len()
        )));
    }
    matches
        .pop()
        .ok_or_else(|| invalid("missing selected simulator"))
}
pub(super) fn resolve_simulator(udid: &str) -> CliResult<Simulator> {
    if !cfg!(target_os = "macos") {
        return Err(invalid("iOS simulator commands require macOS and Xcode"));
    }
    let json: serde_json::Value =
        serde_json::from_slice(&simctl(&["list", "--json"], Duration::from_secs(30))?)
            .context("decode simulator inventory")?;
    let (version, booted) = selection(&json, udid)?;
    if !booted {
        simctl(&["boot", udid], Duration::from_secs(30))?;
    }
    simctl(&["bootstatus", udid, "-b"], Duration::from_secs(180))?;
    let architecture = simctl(
        &["getenv", udid, "SIMULATOR_ARCHS"],
        Duration::from_secs(30),
    )?;
    let runtime = json["runtimes"]
        .as_array()
        .and_then(|runtimes| {
            runtimes.iter().find(|runtime| {
                json["devices"][runtime["identifier"].as_str().unwrap_or("")]
                    .as_array()
                    .is_some_and(|devices| devices.iter().any(|device| device["udid"] == udid))
            })
        })
        .ok_or_else(|| invalid("selected runtime disappeared from inventory"))?;
    let triple = architecture_triple(&architecture, runtime.get("supportedArchitectures"))?;
    Ok(Simulator {
        udid: udid.into(),
        triple: triple.into(),
        version,
    })
}
fn architecture_triple(
    bytes: &[u8],
    supported: Option<&serde_json::Value>,
) -> CliResult<&'static str> {
    let architecture = std::str::from_utf8(bytes)
        .map_err(|_| invalid("SIMULATOR_ARCHS is not UTF-8"))?
        .trim();
    let triple = match architecture {
        "arm64" => "aarch64-apple-ios-sim",
        "x86_64" => "x86_64-apple-ios",
        _ => {
            return Err(invalid(
                "SIMULATOR_ARCHS must contain exactly one supported architecture (arm64 or x86_64)",
            ));
        }
    };
    if let Some(supported) = supported {
        let supported = supported
            .as_array()
            .filter(|values| !values.is_empty() && values.iter().all(serde_json::Value::is_string))
            .ok_or_else(|| invalid("runtime supportedArchitectures metadata is malformed"))?;
        if !supported.iter().any(|value| value == architecture) {
            return Err(invalid(
                "selected device architecture conflicts with its runtime supportedArchitectures",
            ));
        }
    }
    Ok(triple)
}
pub(super) fn configured_bundle(root: &Path) -> CliResult<Option<AppBundle>> {
    let path = root.join("flui.toml");
    match std::fs::symlink_metadata(&path) {
        Ok(_) => {
            let config = crate::config::FluiConfig::load_from(&path)?;
            Ok(Some(AppBundle::of_app(
                &config.app,
                config.app.id.apple_bundle_id(),
            )))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(CliError::context(error, "read application config")),
    }
}
fn plist(app: &Path) -> CliResult<serde_json::Value> {
    let file = app.join("Info.plist");
    let file = file
        .to_str()
        .ok_or_else(|| invalid("bundle plist path must be UTF-8"))?;
    serde_json::from_slice(&tool(
        "plutil",
        &["-convert", "json", "-o", "-", file],
        Duration::from_secs(30),
    )?)
    .context("decode application plist")
}
fn numeric_version(value: &str) -> CliResult<[u32; 3]> {
    let parts = value.split('.').collect::<Vec<_>>();
    if parts.is_empty() || parts.len() > 3 {
        return Err(invalid("invalid numeric OS version"));
    }
    let mut parsed = [0; 3];
    for (index, part) in parts.iter().enumerate() {
        parsed[index] = part
            .parse()
            .map_err(|_| invalid("invalid numeric OS version"))?;
    }
    Ok(parsed)
}
pub(super) fn check_runtime(simulator: &Simulator, app: &Path) -> CliResult<()> {
    let info = plist(app)?;
    let minimum = info["MinimumOSVersion"]
        .as_str()
        .ok_or_else(|| invalid("application is missing deployment minimum"))?;
    if numeric_version(&simulator.version)? < numeric_version(minimum)? {
        return Err(invalid(format!(
            "simulator runtime {} is older than application minimum {minimum}",
            simulator.version
        )));
    }
    Ok(())
}
pub(super) fn run(
    udid: &str,
    release: bool,
    profile: Option<&str>,
    agent: Option<&Session>,
) -> CliResult<()> {
    if profile.is_some_and(|profile| profile != "debug" && profile != "release") {
        return Err(invalid("iOS run supports debug/release profiles only"));
    }
    let simulator = resolve_simulator(udid)?;
    let root = std::env::current_dir()?;
    let bundle = configured_bundle(&root)?;
    let floors = crate::config::project_floors(&root)?;
    let mut context = BuilderContextBuilder::new(root)
        .floors(floors)
        .agent_driver(agent.and_then(Session::driver_feature).map(str::to_owned))
        .platform(Platform::Ios {
            targets: vec![simulator.triple.clone()],
        })
        .target(BuildUnit::DefaultBinary)
        .profile(Profile::of_run(release, profile));
    if let Some(bundle) = bundle {
        context = context.bundle(bundle);
    }
    let context = context.build();
    let runtime = tokio::runtime::Runtime::new().context("start build runtime")?;
    let builder = IosBuilder::new();
    let delivered = runtime
        .block_on(async {
            let artifacts = builder.build_rust(&context).await?;
            builder.build_platform(&context, &artifacts).await
        })
        .context("build iOS application")?;
    check_runtime(&simulator, &delivered.app_binary)?;
    let info = plist(&delivered.app_binary)?;
    let identifier = info["CFBundleIdentifier"]
        .as_str()
        .ok_or_else(|| invalid("missing bundle identifier"))?;
    install(
        &simulator.udid,
        &delivered.app_binary,
        identifier,
        simctl,
        plist,
    )?;
    if let Some(session) = agent {
        return follow_with_agent(&simulator.udid, identifier, session);
    }
    let output = simctl(
        &["launch", &simulator.udid, identifier],
        Duration::from_secs(30),
    )?;
    crate::ui::success(format!(
        "Launched {identifier} on {}: {}",
        simulator.udid,
        String::from_utf8_lossy(&output).trim()
    ))?;
    crate::ui::outro(
        "iOS application launched; simulator runs are one-shot (no desktop hot-reload watcher)",
    )?;
    Ok(())
}

/// Start the installed app with `session`'s endpoint and token and stay with it, since the
/// session goes when the command does: the app's output, then its exit, or Ctrl-C ending it.
fn follow_with_agent(udid: &str, identifier: &str, session: &Session) -> CliResult<()> {
    session.clear_endpoint();
    let followed = super::run::run_to_exit(
        attached_launch(udid, identifier, session),
        "Could not launch the application on the simulator",
    );
    // `simctl` ending does not end the app, and an app left running keeps an agent whose
    // socket the session removed. One that already exited is refused here, which is no failure.
    if let Err(error) = simctl(&["terminate", udid, identifier], Duration::from_secs(30)) {
        crate::ui::debug(format!("the application was not running: {error}"));
    }
    followed
}

/// `simctl launch` that stays until the app exits, with the app's output as its own. A copy
/// of the app already running is ended first: `simctl` would bring it forward with the
/// environment it was started with, and no agent.
fn attached_launch(udid: &str, identifier: &str, session: &Session) -> Command {
    let mut command = Command::new("xcrun");
    command.args([
        "simctl",
        "launch",
        "--console",
        "--terminate-running-process",
        udid,
        identifier,
    ]);
    session.apply_to_simulator(&mut command);
    command
}

fn install(
    udid: &str,
    app: &Path,
    identifier: &str,
    mut command: impl FnMut(&[&str], Duration) -> CliResult<Vec<u8>>,
    inspect: impl Fn(&Path) -> CliResult<serde_json::Value>,
) -> CliResult<()> {
    let app = app
        .to_str()
        .ok_or_else(|| invalid("application path must be UTF-8"))?;
    command(&["install", udid, app], Duration::from_secs(120))?;
    let installed = command(
        &["get_app_container", udid, identifier, "app"],
        Duration::from_secs(30),
    )?;
    let installed = std::str::from_utf8(&installed)
        .map_err(|_| invalid("installed application path is not UTF-8"))?
        .trim();
    if installed.is_empty() || inspect(Path::new(installed))?["CFBundleIdentifier"] != identifier {
        return Err(invalid(
            "installed application identity does not match the staged bundle",
        ));
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use std::ffi::OsStr;

    use super::attached_launch;
    use crate::agent::Session;

    /// The launch hands the app the session's endpoint and token in `simctl`'s spelling for
    /// the child's environment, and replaces a copy already running, which has neither.
    #[test]
    fn the_simulators_app_is_launched_afresh_with_the_sessions_endpoint_and_token() {
        let session = Session::create_unlisted().expect("a session opens");
        let command = attached_launch("UDID", "com.example.app", &session);

        assert_eq!(command.get_program(), "xcrun");
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "simctl",
                "launch",
                "--console",
                "--terminate-running-process",
                "UDID",
                "com.example.app"
            ]
        );
        let given = |name: &str| {
            command
                .get_envs()
                .find(|(key, _)| *key == OsStr::new(name))
                .and_then(|(_, value)| value)
        };
        assert_eq!(
            given("SIMCTL_CHILD_FLUI_AGENT_ENDPOINT"),
            Some(OsStr::new(session.app_endpoint()))
        );
        assert_eq!(
            given("SIMCTL_CHILD_FLUI_AGENT_TOKEN"),
            Some(OsStr::new(&session.credentials().token))
        );
    }
}
