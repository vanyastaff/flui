//! Native simulator selection and one-shot application launch.
use crate::build::{AppBundle, BuildUnit, BuilderContextBuilder, IosBuilder, Platform, Profile};
use crate::error::{CliError, CliResult, ResultExt};
use crate::proc;
use std::{io, num::NonZeroU32, path::Path, process::Command, time::Duration};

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
    let triple = architecture_triple(
        &architecture,
        runtime.get("supportedArchitectures"),
        SimulatorArchitecture::HOST,
    )?;
    Ok(Simulator {
        udid: udid.into(),
        triple: triple.into(),
        version,
    })
}
/// An architecture a simulator's processes run as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SimulatorArchitecture {
    Arm64,
    X86_64,
}

impl SimulatorArchitecture {
    /// The architecture this CLI was built for: `arm64` on Apple silicon, `x86_64` on Intel and
    /// under Rosetta.
    const HOST: Self = if cfg!(target_arch = "aarch64") {
        Self::Arm64
    } else {
        Self::X86_64
    };

    /// The name CoreSimulator gives it.
    const fn name(self) -> &'static str {
        match self {
            Self::Arm64 => "arm64",
            Self::X86_64 => "x86_64",
        }
    }

    const fn other(self) -> Self {
        match self {
            Self::Arm64 => Self::X86_64,
            Self::X86_64 => Self::Arm64,
        }
    }

    /// The Rust target of a simulator build for it.
    const fn triple(self) -> &'static str {
        match self {
            Self::Arm64 => "aarch64-apple-ios-sim",
            Self::X86_64 => "x86_64-apple-ios",
        }
    }
}

/// The Rust target for a simulator that reports `reported` as its
/// `SIMULATOR_ARCHS`, built by a CLI that runs as `host`. A device names one
/// architecture or several separated by whitespace (Xcode 26 installs a
/// runtime as an Apple silicon or a universal variant, `xcodebuild
/// -downloadPlatform iOS -architectureVariant`). The build is for `host` where
/// the device names it, else for the other, and only for one the device's
/// runtime names too where its `supportedArchitectures` names any: an empty
/// list restricts nothing, as an absent one. A device that reports none is
/// read from that list.
fn architecture_triple(
    reported: &[u8],
    supported: Option<&serde_json::Value>,
    host: SimulatorArchitecture,
) -> CliResult<&'static str> {
    let reported =
        std::str::from_utf8(reported).map_err(|_| invalid("SIMULATOR_ARCHS is not UTF-8"))?;
    let supported = supported
        .map(|supported| {
            supported
                .as_array()
                .and_then(|values| {
                    values
                        .iter()
                        .map(serde_json::Value::as_str)
                        .collect::<Option<Vec<&str>>>()
                })
                .ok_or_else(|| invalid("runtime supportedArchitectures metadata is malformed"))
        })
        .transpose()?
        .filter(|names| !names.is_empty());
    let named = reported.split_ascii_whitespace().collect::<Vec<&str>>();
    let runs = if named.is_empty() {
        supported.as_deref().unwrap_or(&[])
    } else {
        &named[..]
    };
    let listed = |name: &str| {
        supported
            .as_deref()
            .is_none_or(|supported| supported.contains(&name))
    };
    let Some(architecture) = [host, host.other()]
        .into_iter()
        .find(|candidate| runs.contains(&candidate.name()) && listed(candidate.name()))
    else {
        return Err(invalid(format!(
            "the simulator names no architecture FLUI builds for (arm64, x86_64) that its runtime names too: SIMULATOR_ARCHS is {:?}, supportedArchitectures {}",
            reported.trim(),
            supported.map_or_else(|| "names none".to_owned(), |names| format!("is {names:?}")),
        )));
    };
    Ok(architecture.triple())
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
pub(super) fn run(udid: &str, release: bool, profile: Option<&str>) -> CliResult<()> {
    if profile.is_some_and(|profile| profile != "debug" && profile != "release") {
        return Err(invalid("iOS run supports debug/release profiles only"));
    }
    let simulator = resolve_simulator(udid)?;
    let root = std::env::current_dir()?;
    let bundle = configured_bundle(&root)?;
    let floors = crate::config::project_floors(&root)?;
    let mut context = BuilderContextBuilder::new(root)
        .floors(floors)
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
    let output = install_and_launch(
        &simulator.udid,
        &delivered.app_binary,
        identifier,
        simctl,
        plist,
    )?;
    let pid = launched_pid(&output, identifier);
    crate::ui::emit(
        "run.ios.start",
        &serde_json::json!({ "device": simulator.udid, "bundle": identifier, "pid": pid }),
    );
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

fn install_and_launch(
    udid: &str,
    app: &Path,
    identifier: &str,
    mut command: impl FnMut(&[&str], Duration) -> CliResult<Vec<u8>>,
    inspect: impl Fn(&Path) -> CliResult<serde_json::Value>,
) -> CliResult<Vec<u8>> {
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
    command(&["launch", udid, identifier], Duration::from_secs(30))
}

/// The process `simctl launch` started for `identifier`, which it prints as
/// `<bundle identifier>: <pid>`; `None` when its output names none. A process
/// is a positive number in digits alone: `0` names the caller's own process
/// group to `kill`, never a launched application.
fn launched_pid(output: &[u8], identifier: &str) -> Option<NonZeroU32> {
    std::str::from_utf8(output).ok()?.lines().find_map(|line| {
        let pid = line.trim().strip_prefix(identifier)?.strip_prefix(": ")?;
        pid.bytes()
            .all(|digit| digit.is_ascii_digit())
            .then(|| pid.parse::<NonZeroU32>().ok())?
    })
}

#[cfg(test)]
mod tests {
    use super::{SimulatorArchitecture, architecture_triple, launched_pid};
    use std::num::NonZeroU32;

    #[test]
    fn the_launched_process_is_read_from_what_simctl_prints() {
        let id = "com.test.counter";
        for (output, expected) in [
            ("com.test.counter: 4127\n", Some(4127)),
            ("  com.test.counter: 4127  \r\n", Some(4127)),
            ("a line before it\ncom.test.counter: 9\n", Some(9)),
            // Another bundle whose identifier starts with this one.
            ("com.test.counter.widget: 4127\n", None),
            ("com.test.counter 4127\n", None),
            ("com.test.counter: -1\n", None),
            ("com.test.counter: 99999999999\n", None),
            ("com.test.counter: \n", None),
            // No process: to `kill`, 0 is the caller's own group.
            ("com.test.counter: 0\n", None),
            ("com.test.counter: 00\n", None),
            ("com.test.counter: +4127\n", None),
            ("", None),
        ] {
            assert_eq!(
                launched_pid(output.as_bytes(), id).map(NonZeroU32::get),
                expected,
                "{output:?}"
            );
        }
        assert_eq!(launched_pid(&[0xff, 0xfe], id), None, "not UTF-8");
    }

    #[test]
    fn a_simulator_is_built_for_the_clis_own_architecture_where_it_runs_it() {
        use SimulatorArchitecture::{Arm64, X86_64};
        const ARM: &str = "aarch64-apple-ios-sim";
        const INTEL: &str = "x86_64-apple-ios";
        let both = serde_json::json!(["arm64", "x86_64"]);
        let arm = serde_json::json!(["arm64"]);
        let intel = serde_json::json!(["x86_64"]);
        let none = serde_json::json!([]);
        for (reported, supported, host, expected) in [
            ("arm64\n", None, Arm64, Some(ARM)),
            ("x86_64\n", None, X86_64, Some(INTEL)),
            // A device may name both, in either order.
            ("arm64 x86_64\n", Some(&both), Arm64, Some(ARM)),
            ("arm64 x86_64\n", Some(&both), X86_64, Some(INTEL)),
            ("x86_64 arm64", None, Arm64, Some(ARM)),
            ("arm64\tx86_64\r\n", None, X86_64, Some(INTEL)),
            // The other one, where the device does not run the CLI's own.
            ("x86_64", Some(&both), Arm64, Some(INTEL)),
            ("arm64", None, X86_64, Some(ARM)),
            // A device that reports none is read from its runtime.
            ("", Some(&arm), Arm64, Some(ARM)),
            ("\n", Some(&both), X86_64, Some(INTEL)),
            ("  ", Some(&intel), Arm64, Some(INTEL)),
            ("", None, Arm64, None),
            // A name is a whole word.
            ("arm64e", None, Arm64, None),
            ("i386", Some(&both), X86_64, None),
            ("arm64,x86_64", None, Arm64, None),
            // The runtime's list holds the choice wherever it names any.
            ("arm64", Some(&intel), Arm64, None),
            ("arm64 x86_64", Some(&intel), Arm64, Some(INTEL)),
            ("x86_64", Some(&arm), X86_64, None),
            // An empty list restricts nothing and names nothing.
            ("arm64", Some(&none), Arm64, Some(ARM)),
            ("arm64 x86_64", Some(&none), X86_64, Some(INTEL)),
            ("", Some(&none), Arm64, None),
        ] {
            let triple = architecture_triple(reported.as_bytes(), supported, host).ok();
            assert_eq!(
                triple, expected,
                "{reported:?} with {supported:?} on {host:?}"
            );
        }
        for malformed in [
            serde_json::json!(["arm64", 64]),
            serde_json::json!("arm64"),
            serde_json::Value::Null,
        ] {
            let refusal = architecture_triple(b"arm64", Some(&malformed), Arm64)
                .expect_err("a list that is no list of names")
                .to_string();
            assert!(refusal.contains("malformed"), "{malformed}: {refusal}");
        }
        assert!(
            architecture_triple(&[0xff, 0xfe], None, Arm64).is_err(),
            "not UTF-8"
        );
        for (supported, read) in [(Some(&arm), "is [\"arm64\"]"), (None, "names none")] {
            let refusal = architecture_triple(b"riscv64\n", supported, X86_64)
                .expect_err("no architecture FLUI builds for")
                .to_string();
            assert!(
                refusal.contains("SIMULATOR_ARCHS is \"riscv64\"")
                    && refusal.contains(&format!("supportedArchitectures {read}")),
                "the refusal names what was read: {refusal}"
            );
        }
    }

    /// The CLI's own architecture is the one it was compiled for, read here the other way:
    /// from the name the standard library gives the target.
    #[test]
    fn the_clis_own_architecture_is_its_targets() {
        let expected = if std::env::consts::ARCH == "aarch64" {
            SimulatorArchitecture::Arm64
        } else {
            SimulatorArchitecture::X86_64
        };
        assert_eq!(SimulatorArchitecture::HOST, expected);
    }
}
