//! `flui doctor`: audit the toolchains FLUI can build against.
//!
//! Checks are data (see [`Check`]), not print statements, so the same pass
//! renders as `[✓]/[!]/[✗]` lines in human mode and as NDJSON
//! `doctor.check` / `doctor.summary` events in `--json` mode. `rustc`,
//! `cargo`, `rustup` and `git` are always required; Android/iOS/Web
//! toolchains only warn unless the caller asked for that section
//! explicitly (`--android`/`--ios`/`--web`), in which case a missing piece
//! of *that* section becomes an error.

use crate::error::{CliError, CliResult};
use crate::proc::{self, PROBE_TIMEOUT};
use crate::ui;
use console::style;
use serde::Serialize;
use std::fmt::Write as _;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

mod domains;
mod project;

/// The budget for `rustup target add`, which downloads a component.
const FIX_TIMEOUT: Duration = Duration::from_mins(10);

/// Options of `flui doctor`.
#[derive(Debug, Clone, Default)]
pub(crate) struct DoctorOptions {
    /// Show paths and full version strings.
    pub(crate) verbose: bool,
    /// Check only the Android toolchain.
    pub(crate) android: bool,
    /// Check only the iOS toolchain.
    pub(crate) ios: bool,
    /// Check only the Web toolchain.
    pub(crate) web: bool,
    /// Run automatable fixes (currently: missing `rustup` targets), then
    /// re-check.
    pub(crate) fix: bool,
    /// Manifests FLUI does not write (an embedding project's
    /// `AndroidManifest.xml`, `PrivacyInfo.xcprivacy` or `Info.plist`) to check against what
    /// the crates of the project in the current directory declare.
    pub(crate) manifests: Vec<PathBuf>,
    /// Fetch each associated domain's `apple-app-site-association` and
    /// `assetlinks.json` and check that they open the application.
    pub(crate) domains: bool,
    /// The member whose domains `domains` checks: `--example` or
    /// `--package`, as `flui build` takes them.
    pub(crate) unit: crate::commands::build::UnitSelection,
}

/// Severity of one [`Check`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    /// The tool or capability is present and usable.
    Ok,
    /// Missing, but only a required piece if the caller opted into this
    /// section; otherwise cosmetic.
    Warn,
    /// Missing a piece that is required in this run.
    Error,
}

/// A fix for a failing [`Check`], carried structurally rather than as free
/// text describing it. `--fix` matches on the variant instead of re-parsing
/// the rendered hint (e.g. via `strip_prefix("rustup target add ")`), so the
/// automation can never drift from what is shown to the user.
#[derive(Debug, Clone)]
enum Fix {
    /// `rustup target add <targets...>` — the only shape `--fix` runs
    /// automatically.
    RustupTargets(Vec<String>),
    /// Anything else: shown as a hint in both modes, never executed.
    Manual(String),
}

impl Fix {
    fn manual(text: impl Into<String>) -> Self {
        Self::Manual(text.into())
    }

    /// The text shown in human mode and in the JSON `fix` field. The single
    /// place that turns a [`Fix`] into prose, so the rendered hint and the
    /// command `--fix` runs can never disagree.
    fn rendered(&self) -> String {
        match self {
            Self::RustupTargets(targets) => format!("rustup target add {}", targets.join(" ")),
            Self::Manual(text) => text.clone(),
        }
    }
}

/// One thing `doctor` looked at.
#[derive(Debug, Clone)]
struct Check {
    id: &'static str,
    section: &'static str,
    title: &'static str,
    status: Status,
    detail: String,
    /// A fix for this check, if one exists.
    fix: Option<Fix>,
    path: Option<PathBuf>,
    /// What the check could not see, such as entries a manifest merger adds.
    note: Option<&'static str>,
    /// The address the check fetched.
    url: Option<String>,
}

impl Check {
    fn ok(id: &'static str, section: &'static str, title: &'static str, detail: String) -> Self {
        Self {
            id,
            section,
            title,
            status: Status::Ok,
            detail,
            fix: None,
            path: None,
            note: None,
            url: None,
        }
    }

    fn with_path(mut self, path: Option<PathBuf>) -> Self {
        self.path = path;
        self
    }

    fn with_note(mut self, note: &'static str) -> Self {
        self.note = Some(note);
        self
    }

    fn with_url(mut self, url: String) -> Self {
        self.url = Some(url);
        self
    }

    fn failing(
        id: &'static str,
        section: &'static str,
        title: &'static str,
        status: Status,
        detail: String,
        fix: Option<Fix>,
    ) -> Self {
        debug_assert_ne!(status, Status::Ok, "use Check::ok for a passing check");
        Self {
            id,
            section,
            title,
            status,
            detail,
            fix,
            path: None,
            note: None,
            url: None,
        }
    }

    /// `Error` when `promote`, `Warn` otherwise — the required-vs-optional
    /// rule for a section the caller may or may not have selected.
    fn missing(promote: bool) -> Status {
        if promote { Status::Error } else { Status::Warn }
    }
}

/// NDJSON payload for one `doctor.check` event.
#[derive(Serialize)]
struct CheckEvent<'a> {
    id: &'a str,
    section: &'a str,
    title: &'a str,
    status: Status,
    detail: &'a str,
    fix: Option<String>,
    path: Option<String>,
    note: Option<&'a str>,
    url: Option<&'a str>,
}

impl<'a> From<&'a Check> for CheckEvent<'a> {
    fn from(check: &'a Check) -> Self {
        Self {
            id: check.id,
            section: check.section,
            title: check.title,
            status: check.status,
            detail: &check.detail,
            fix: check.fix.as_ref().map(Fix::rendered),
            path: check.path.as_deref().map(ui::path),
            note: check.note,
            url: check.url.as_deref(),
        }
    }
}

/// NDJSON payload for the closing `doctor.summary` event.
#[derive(Serialize)]
struct Summary {
    ok: usize,
    warn: usize,
    error: usize,
    total: usize,
    exit_code: i32,
}

fn summarize(checks: &[Check]) -> Summary {
    let ok = checks.iter().filter(|c| c.status == Status::Ok).count();
    let warn = checks.iter().filter(|c| c.status == Status::Warn).count();
    let error = checks.iter().filter(|c| c.status == Status::Error).count();
    Summary {
        ok,
        warn,
        error,
        total: checks.len(),
        exit_code: if error > 0 {
            crate::error::exit_code::ENVIRONMENT
        } else {
            crate::error::exit_code::SUCCESS
        },
    }
}

/// Execute `flui doctor`.
pub(crate) fn execute(options: DoctorOptions) -> CliResult<()> {
    let _ = ui::intro(style(" flui doctor ").on_cyan().black());

    let mut checks = run_checks(&options);

    if options.fix {
        run_autofix(&checks);
        // Re-check: a fix may have changed the answer.
        checks = run_checks(&options);
    }

    // The report box carries every line in normal human mode; the bare
    // warning/error lines exist for `--quiet`, where the box is suppressed
    // but a failure must still be visible. JSON consumers read the events.
    let bare_lines = ui::is_quiet() && !ui::is_json();
    for check in &checks {
        ui::emit("doctor.check", &CheckEvent::from(check));
        if !bare_lines {
            continue;
        }
        match check.status {
            Status::Warn => {
                let _ = ui::warning(format!("{}: {}", check.title, check.detail));
            }
            Status::Error => {
                let _ = ui::error(format!("{}: {}", check.title, check.detail));
            }
            Status::Ok => {}
        }
    }

    let _ = ui::note("Environment Check", render_report(&checks));

    let summary = summarize(&checks);
    ui::emit("doctor.summary", &summary);

    if summary.error > 0 {
        let _ = ui::outro_cancel(format!(
            "{} of {} checks failed. Please fix the issues above.",
            summary.error, summary.total
        ));
        Err(CliError::EnvironmentCheckFailed {
            failed: summary.error,
            total: summary.total,
        })
    } else {
        let _ = ui::outro(style("All required checks passed!").green());
        Ok(())
    }
}

/// Build the full set of checks for this invocation.
fn run_checks(options: &DoctorOptions) -> Vec<Check> {
    let DoctorOptions {
        verbose,
        android,
        ios,
        web,
        fix: _,
        ref manifests,
        domains,
        ref unit,
    } = *options;

    let installed_targets = rustup_installed_targets();

    let mut checks = core_checks(verbose, installed_targets.as_deref());

    let check_all = !android && !ios && !web;

    if android || check_all {
        checks.extend(android_checks(
            verbose,
            android,
            installed_targets.as_deref(),
        ));
    }

    if ios || check_all {
        checks.extend(ios_checks(verbose, ios, installed_targets.as_deref()));
    }

    if web || check_all {
        checks.extend(web_checks(verbose, web, installed_targets.as_deref()));
    }

    match std::env::current_dir() {
        Ok(dir) => checks.extend(project::project_checks(&dir, manifests, domains, unit)),
        Err(error) if !manifests.is_empty() || domains => checks.push(Check::failing(
            "project.manifest",
            "project",
            "Manifest",
            Status::Error,
            format!("cannot read the current directory: {error}"),
            None,
        )),
        Err(_) => {}
    }

    checks
}

// ============================================================================
// Process probing
// ============================================================================

/// The outcome of running a probe command, distinguishing the reasons a
/// check can fail so the detail text is specific rather than a generic "no".
enum Probe {
    Success(Output),
    Failed(Output),
    NotFound,
    TimedOut,
    Error(std::io::Error),
}

fn probe(command: &mut Command) -> Probe {
    match proc::output_with_timeout(command, PROBE_TIMEOUT) {
        Ok(output) if output.status.success() => Probe::Success(output),
        Ok(output) => Probe::Failed(output),
        Err(error) if error.kind() == ErrorKind::TimedOut => Probe::TimedOut,
        Err(error) if error.kind() == ErrorKind::NotFound => Probe::NotFound,
        Err(error) => Probe::Error(error),
    }
}

impl Probe {
    /// A one-line reason this probe did not succeed, for a check's detail.
    fn failure_detail(&self, tool: &str) -> String {
        match self {
            Self::Success(_) => unreachable!("caller checks for Success first"),
            Self::Failed(output) => {
                let stderr = String::from_utf8_lossy(&output.stderr);
                let line = stderr
                    .lines()
                    .next()
                    .unwrap_or("exited with an error")
                    .trim();
                format!("{tool} exited unsuccessfully: {line}")
            }
            Self::NotFound => format!("{tool} not found on PATH"),
            Self::TimedOut => format!("{tool} did not answer within {PROBE_TIMEOUT:?}"),
            Self::Error(error) => format!("{tool} could not be run: {error}"),
        }
    }
}

fn rustup_installed_targets() -> Option<Vec<String>> {
    let output = proc::probe_stdout(
        Command::new("rustup").args(["target", "list", "--installed"]),
        PROBE_TIMEOUT,
    )?;
    Some(output.lines().map(str::trim).map(str::to_owned).collect())
}

fn host_triple() -> Option<String> {
    let output = proc::probe_stdout(Command::new("rustc").arg("-vV"), PROBE_TIMEOUT)?;
    output
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .map(str::trim)
        .map(str::to_owned)
}

/// The first whitespace-separated token that looks like a version number
/// (starts with an ASCII digit), e.g. `"1.90.0"` out of `"rustc 1.90.0
/// (abcdef 2024-01-01)"`.
fn version_token(text: &str) -> Option<&str> {
    text.split_whitespace()
        .find(|token| token.starts_with(|c: char| c.is_ascii_digit()))
}

fn digits_prefix(text: &str) -> Option<u64> {
    let digits: String = text.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        None
    } else {
        digits.parse().ok()
    }
}

/// `"1.97.0"` -> `Some((1, 97))`; ignores anything past the minor component.
fn major_minor(version: &str) -> Option<(u64, u64)> {
    let mut parts = version.split('.');
    let major = digits_prefix(parts.next()?)?;
    let minor = parts.next().and_then(digits_prefix).unwrap_or(0);
    Some((major, minor))
}

// ============================================================================
// Rustup targets (shared shape for Android/iOS/Web)
// ============================================================================

/// A check over a set of `rustup` targets a section needs, e.g. the four
/// Android ABIs. Reused by Android, iOS and Web since the shape — "which of
/// these targets are installed" — is identical.
fn targets_check(
    id: &'static str,
    section: &'static str,
    title: &'static str,
    wanted: &[&'static str],
    installed: Option<&[String]>,
    promote: bool,
) -> Check {
    let Some(installed) = installed else {
        return Check::failing(
            id,
            section,
            title,
            Status::Warn,
            "cannot verify: rustup not found".to_string(),
            None,
        );
    };

    let missing: Vec<String> = wanted
        .iter()
        .filter(|target| !installed.iter().any(|t| t == *target))
        .map(ToString::to_string)
        .collect();

    if missing.is_empty() {
        Check::ok(id, section, title, "all installed".to_string())
    } else {
        let detail = format!("missing {}", missing.join(", "));
        Check::failing(
            id,
            section,
            title,
            Check::missing(promote),
            detail,
            Some(Fix::RustupTargets(missing)),
        )
    }
}

// ============================================================================
// Core: rustc, host target, cargo, rustup, git — always required
// ============================================================================

fn core_checks(verbose: bool, installed_targets: Option<&[String]>) -> Vec<Check> {
    vec![
        Check::ok(
            "core.flui-cli",
            "core",
            "FLUI CLI",
            format!("v{}", env!("CARGO_PKG_VERSION")),
        ),
        check_rustc(verbose),
        check_host_target(installed_targets),
        check_tool_version("core.cargo", "Cargo", "cargo", &["--version"], verbose),
        check_tool_version("core.rustup", "rustup", "rustup", &["--version"], verbose),
        check_tool_version("core.git", "Git", "git", &["--version"], verbose),
    ]
}

/// A `rustc` older than FLUI builds with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RefusedRustc {
    /// What was found against what is needed.
    pub(crate) detail: String,
    /// The oldest release FLUI builds with.
    pub(crate) minimum: &'static str,
}

/// The `rustc` that builds a project in `dir`, when FLUI refuses it. A compiler that is missing or
/// does not say its version is not refused here: cargo says why it cannot run.
pub(crate) fn refused_rustc(dir: &Path) -> Option<RefusedRustc> {
    let Probe::Success(output) = probe(Command::new("rustc").arg("--version").current_dir(dir))
    else {
        return None;
    };
    refused_version(String::from_utf8_lossy(&output.stdout).trim())
}

/// The refusal of the compiler whose `--version` printed `text`, when it is too old.
fn refused_version(text: &str) -> Option<RefusedRustc> {
    let minimum = env!("CARGO_PKG_RUST_VERSION");
    let found = version_token(text).and_then(major_minor)?;
    (found < major_minor(minimum)?).then(|| RefusedRustc {
        detail: format!("{text} is older than {minimum}, the oldest FLUI builds with"),
        minimum,
    })
}

fn check_rustc(verbose: bool) -> Check {
    const ID: &str = "core.rustc";
    const SECTION: &str = "core";
    const TITLE: &str = "Rust";

    match probe(Command::new("rustc").arg("--version")) {
        Probe::Success(output) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if let Some(refused) = refused_version(&text) {
                Check::failing(
                    ID,
                    SECTION,
                    TITLE,
                    Status::Error,
                    refused.detail,
                    Some(Fix::manual("rustup update")),
                )
            } else {
                let path = verbose.then(|| which::which("rustc").ok()).flatten();
                Check::ok(ID, SECTION, TITLE, text).with_path(path)
            }
        }
        probe => Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            probe.failure_detail("rustc"),
            Some(Fix::manual("Install from https://rustup.rs/")),
        ),
    }
}

fn check_host_target(installed_targets: Option<&[String]>) -> Check {
    const ID: &str = "core.host-target";
    const SECTION: &str = "core";
    const TITLE: &str = "Host target";

    let Some(triple) = host_triple() else {
        return Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            "could not determine the host target (rustc -vV failed)".to_string(),
            None,
        );
    };

    let Some(installed) = installed_targets else {
        return Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Warn,
            format!("cannot verify {triple}: rustup not found"),
            None,
        );
    };

    if installed.iter().any(|t| t == &triple) {
        Check::ok(ID, SECTION, TITLE, triple)
    } else {
        Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Error,
            format!("{triple} is not installed"),
            Some(Fix::RustupTargets(vec![triple])),
        )
    }
}

/// A tool whose presence is proven by running it with `args` and requiring
/// success; used for `cargo --version`, `rustup --version`, `git
/// --version`.
fn check_tool_version(
    id: &'static str,
    title: &'static str,
    program: &str,
    args: &[&str],
    verbose: bool,
) -> Check {
    match probe(Command::new(program).args(args)) {
        Probe::Success(output) => {
            let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let path = verbose.then(|| which::which(program).ok()).flatten();
            Check::ok(id, "core", title, text).with_path(path)
        }
        probe => Check::failing(
            id,
            "core",
            title,
            Status::Error,
            probe.failure_detail(program),
            Some(Fix::manual(format!(
                "Install {program} and ensure it is on PATH"
            ))),
        ),
    }
}

// ============================================================================
// Android
// ============================================================================

const ANDROID_TARGETS: [&str; 4] = [
    "aarch64-linux-android",
    "armv7-linux-androideabi",
    "i686-linux-android",
    "x86_64-linux-android",
];

fn android_checks(
    verbose: bool,
    promote: bool,
    installed_targets: Option<&[String]>,
) -> Vec<Check> {
    let sdk_home = std::env::var("ANDROID_HOME")
        .or_else(|_| std::env::var("ANDROID_SDK_ROOT"))
        .ok();

    let sdk_check = check_android_sdk(sdk_home.as_deref(), promote);
    let sdk_path = sdk_home
        .as_deref()
        .filter(|_| sdk_check.status == Status::Ok)
        .map(PathBuf::from);

    let mut checks = vec![sdk_check, check_adb(verbose, promote)];
    // Without an SDK home the NDK and build-tools rows could only say
    // "cannot check" — the SDK row already carries that failure, so do not
    // repeat it.
    if let Some(sdk_path) = sdk_path.as_deref() {
        checks.push(check_android_ndk(Some(sdk_path), promote));
        checks.push(check_android_build_tools(sdk_path, promote));
    }
    checks.push(check_cargo_ndk(promote));
    checks.push(check_java(verbose, promote));
    checks.push(targets_check(
        "android.targets",
        "android",
        "Android targets",
        &ANDROID_TARGETS,
        installed_targets,
        promote,
    ));
    checks
}

fn check_android_sdk(sdk_home: Option<&str>, promote: bool) -> Check {
    const ID: &str = "android.sdk";
    const SECTION: &str = "android";
    const TITLE: &str = "Android SDK";

    let Some(sdk_home) = sdk_home else {
        return Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            "ANDROID_HOME / ANDROID_SDK_ROOT not set".to_string(),
            Some(Fix::manual("export ANDROID_HOME=<path to Android SDK>")),
        );
    };

    if std::path::Path::new(sdk_home).is_dir() {
        Check::ok(ID, SECTION, TITLE, sdk_home.to_string())
    } else {
        Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            format!("{sdk_home} does not exist"),
            None,
        )
    }
}

fn check_adb(verbose: bool, promote: bool) -> Check {
    const ID: &str = "android.adb";
    const SECTION: &str = "android";
    const TITLE: &str = "adb";

    match which::which("adb") {
        Ok(path) => Check::ok(ID, SECTION, TITLE, "found on PATH".to_string())
            .with_path(verbose.then_some(path)),
        Err(_) => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            "adb not found on PATH".to_string(),
            Some(Fix::manual("install the Android SDK Platform Tools")),
        ),
    }
}

/// `aapt2`, `zipalign` and `apksigner`: what packages an APK when the
/// project has no Gradle wrapper.
fn check_android_build_tools(sdk_home: &std::path::Path, promote: bool) -> Check {
    const ID: &str = "android.build-tools";
    const SECTION: &str = "android";
    const TITLE: &str = "Android build-tools";

    let build_tools = sdk_home.join("build-tools");
    let newest = std::fs::read_dir(&build_tools)
        .ok()
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|entry| entry.path().is_dir())
        .filter(|entry| {
            ["aapt2", "zipalign", "apksigner"].iter().all(|tool| {
                let path = entry.path();
                path.join(tool).is_file()
                    || path.join(format!("{tool}.exe")).is_file()
                    || path.join(format!("{tool}.bat")).is_file()
            })
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .max();
    match newest {
        Some(version) => Check::ok(ID, SECTION, TITLE, version),
        None => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            format!(
                "no build-tools with aapt2, zipalign and apksigner under {}",
                build_tools.display()
            ),
            Some(Fix::manual("sdkmanager \"build-tools;35.0.0\"")),
        ),
    }
}

/// `cargo ndk` compiles the project's library as a `cdylib` for Android.
fn check_cargo_ndk(promote: bool) -> Check {
    const ID: &str = "android.cargo-ndk";
    const SECTION: &str = "android";
    const TITLE: &str = "cargo-ndk";

    match proc::probe_stdout(
        std::process::Command::new("cargo").args(["ndk", "--version"]),
        PROBE_TIMEOUT,
    ) {
        Some(version) => Check::ok(ID, SECTION, TITLE, version),
        None => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            "cargo-ndk not found".to_string(),
            Some(Fix::manual("cargo install cargo-ndk --locked")),
        ),
    }
}

fn check_android_ndk(sdk_home: Option<&std::path::Path>, promote: bool) -> Check {
    const ID: &str = "android.ndk";
    const SECTION: &str = "android";
    const TITLE: &str = "Android NDK";

    let Some(sdk_home) = sdk_home else {
        return Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            "cannot check: Android SDK home is unknown".to_string(),
            None,
        );
    };

    let ndk_path = sdk_home.join("ndk");
    if ndk_path.is_dir() {
        Check::ok(ID, SECTION, TITLE, ndk_path.display().to_string())
    } else {
        Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            format!("{} not found", ndk_path.display()),
            Some(Fix::manual(
                "install the NDK via Android Studio's SDK Manager",
            )),
        )
    }
}

/// The version line of what `java -version` prints, `openjdk version "21.0.2" 2024-01-16`. The
/// JVM prints a line of its own before it for each options variable it picked up.
fn java_version(printed: &str) -> String {
    printed
        .lines()
        .map(str::trim)
        .find(|line| line.contains(" version \""))
        .unwrap_or("version unknown")
        .to_string()
}

/// `java -version` needs `status.success()`, not just a spawn: on macOS
/// without a JDK installed, Apple's `/usr/bin/java` stub *runs* and prints
/// "Unable to locate a Java Runtime" to stderr, then exits non-zero — a
/// bare "did it spawn" check reports that as success.
fn check_java(verbose: bool, promote: bool) -> Check {
    const ID: &str = "android.java";
    const SECTION: &str = "android";
    const TITLE: &str = "Java";

    match probe(Command::new("java").arg("-version")) {
        Probe::Success(output) => {
            let line = java_version(&String::from_utf8_lossy(&output.stderr));
            let path = verbose.then(|| which::which("java").ok()).flatten();
            Check::ok(ID, SECTION, TITLE, line).with_path(path)
        }
        probe => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            probe.failure_detail("java"),
            Some(Fix::manual("Download a JDK from https://adoptium.net/")),
        ),
    }
}

// ============================================================================
// iOS
// ============================================================================

#[cfg(target_os = "macos")]
const IOS_TARGETS: [&str; 3] = [
    "aarch64-apple-ios",
    "aarch64-apple-ios-sim",
    "x86_64-apple-ios",
];

#[cfg(target_os = "macos")]
fn ios_checks(verbose: bool, promote: bool, installed_targets: Option<&[String]>) -> Vec<Check> {
    vec![
        check_xcode(verbose, promote),
        check_simctl(promote),
        targets_check(
            "ios.targets",
            "ios",
            "iOS targets",
            &IOS_TARGETS,
            installed_targets,
            promote,
        ),
    ]
}

#[cfg(not(target_os = "macos"))]
fn ios_checks(_verbose: bool, promote: bool, _installed_targets: Option<&[String]>) -> Vec<Check> {
    if promote {
        // `--ios` was selected explicitly on a non-macOS host: the
        // required-vs-optional rule promotes a missing piece of the
        // selected section to `Error`, same as every other check here.
        vec![Check::failing(
            "ios.platform",
            "ios",
            "iOS",
            Check::missing(promote),
            "iOS builds need macOS".to_string(),
            None,
        )]
    } else {
        Vec::new()
    }
}

#[cfg(target_os = "macos")]
fn check_xcode(verbose: bool, promote: bool) -> Check {
    const ID: &str = "ios.xcode";
    const SECTION: &str = "ios";
    const TITLE: &str = "Xcode";

    match probe(Command::new("xcode-select").arg("-p")) {
        Probe::Success(output) => {
            let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
            let check = Check::ok(
                ID,
                SECTION,
                TITLE,
                "command line tools installed".to_string(),
            );
            if verbose {
                check.with_path(Some(PathBuf::from(path)))
            } else {
                check
            }
        }
        probe => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            probe.failure_detail("xcode-select"),
            Some(Fix::manual("xcode-select --install")),
        ),
    }
}

#[cfg(target_os = "macos")]
fn check_simctl(promote: bool) -> Check {
    const ID: &str = "ios.simctl";
    const SECTION: &str = "ios";
    const TITLE: &str = "iOS simulators";

    match probe(Command::new("xcrun").args(["simctl", "list", "-j", "devices", "available"])) {
        Probe::Success(_) => Check::ok(ID, SECTION, TITLE, "simctl responded".to_string()),
        probe => Check::failing(
            ID,
            SECTION,
            TITLE,
            Check::missing(promote),
            probe.failure_detail("xcrun simctl"),
            Some(Fix::manual("open Xcode once to finish its first-run setup")),
        ),
    }
}

// ============================================================================
// Web
// ============================================================================

fn web_checks(_verbose: bool, promote: bool, installed_targets: Option<&[String]>) -> Vec<Check> {
    vec![
        targets_check(
            "web.wasm-target",
            "web",
            "WASM target",
            &["wasm32-unknown-unknown"],
            installed_targets,
            promote,
        ),
        check_wasm_tooling(),
    ]
}

/// `wasm-bindgen` is what `flui build web` and `flui run --device
/// browser:…` call after `cargo build --target wasm32-unknown-unknown`. Its
/// version must match the project's `wasm-bindgen` crate, which only a
/// project can tell; the build checks that, this only asks whether the tool
/// is there at all.
fn check_wasm_tooling() -> Check {
    const ID: &str = "web.tooling";
    const SECTION: &str = "web";
    const TITLE: &str = "wasm-bindgen";

    match crate::proc::probe_stdout(
        std::process::Command::new("wasm-bindgen").arg("--version"),
        crate::proc::PROBE_TIMEOUT,
    ) {
        Some(version) => Check::ok(ID, SECTION, TITLE, version),
        None => Check::failing(
            ID,
            SECTION,
            TITLE,
            Status::Warn,
            "wasm-bindgen not found (needed for web builds)".to_string(),
            Some(Fix::manual("cargo install wasm-bindgen-cli --locked")),
        ),
    }
}

// ============================================================================
// --fix
// ============================================================================

/// Run every automatable fix among the current `Error` checks, then let the
/// caller re-run [`run_checks`] to see whether it worked. Only `rustup
/// target add ...` hints are automated; anything else (Xcode, an SDK) is
/// reported and left alone.
fn run_autofix(checks: &[Check]) {
    let mut targets: Vec<String> = Vec::new();
    let mut unfixable: Vec<&Check> = Vec::new();

    for check in checks {
        if check.status != Status::Error {
            continue;
        }
        match &check.fix {
            Some(Fix::RustupTargets(wanted)) => targets.extend(wanted.iter().cloned()),
            Some(Fix::Manual(_)) => unfixable.push(check),
            None => {}
        }
    }
    targets.sort_unstable();
    targets.dedup();

    for check in unfixable {
        let fix = check
            .fix
            .as_ref()
            .map_or_else(|| "no suggested fix".to_string(), Fix::rendered);
        let _ = ui::warning(format!("cannot automatically fix {}: {fix}", check.title));
    }

    if targets.is_empty() {
        return;
    }

    let command_text = format!("rustup target add {}", targets.join(" "));
    let _ = ui::step(format!("Running: {command_text}"));

    let ok = matches!(
        proc::output_with_timeout(Command::new("rustup").arg("target").arg("add").args(&targets), FIX_TIMEOUT),
        Ok(output) if output.status.success()
    );

    ui::emit(
        "doctor.fix",
        &serde_json::json!({ "command": command_text, "ok": ok }),
    );

    if ok {
        let _ = ui::success(format!("Installed: {}", targets.join(", ")));
    } else {
        let _ = ui::warning(format!("Failed to run: {command_text}"));
    }
}

// ============================================================================
// Human-mode rendering
// ============================================================================

fn status_icon(status: Status) -> console::StyledObject<&'static str> {
    match status {
        Status::Ok => style("✓").green(),
        Status::Warn => style("!").yellow(),
        Status::Error => style("✗").red(),
    }
}

fn render_report(checks: &[Check]) -> String {
    let mut report = String::new();
    let mut current_section: Option<&str> = None;

    for check in checks {
        if current_section != Some(check.section) {
            if current_section.is_some() {
                report.push('\n');
            }
            let _ = writeln!(report, "{}", style(section_heading(check.section)).bold());
            current_section = Some(check.section);
        }

        let _ = write!(
            report,
            "[{}] {}: {}",
            status_icon(check.status),
            check.title,
            check.detail
        );
        if let Some(path) = &check.path {
            let _ = write!(report, " ({})", path.display());
        }
        report.push('\n');

        if let Some(fix) = &check.fix {
            let _ = writeln!(report, "    {}", style(fix.rendered()).dim());
        }
        if let Some(note) = check.note {
            let _ = writeln!(report, "    {}", style(format!("note: {note}")).dim());
        }
    }

    report.trim_end().to_string()
}

fn section_heading(section: &str) -> &'static str {
    match section {
        "core" => "Core",
        "android" => "Android",
        "ios" => "iOS",
        "web" => "Web",
        "project" => "Project",
        _ => "Other",
    }
}

#[cfg(test)]
mod tests {
    use super::{java_version, refused_version};

    #[test]
    fn a_compiler_older_than_flui_builds_with_is_refused_by_both_versions() {
        let minimum = env!("CARGO_PKG_RUST_VERSION");
        let refused = refused_version("rustc 1.9.0 (e4e8b6668 2016-05-18)").expect("it is older");
        assert_eq!(refused.minimum, minimum);
        assert_eq!(
            refused.detail,
            format!(
                "rustc 1.9.0 (e4e8b6668 2016-05-18) is older than {minimum}, the oldest FLUI builds with"
            )
        );
        for accepted in [
            format!("rustc {minimum}.0 (abcdef012 2026-12-01)"),
            "rustc 2.0.0-nightly (abcdef012 2030-01-01)".to_owned(),
            "a compiler that does not say its version".to_owned(),
        ] {
            assert_eq!(refused_version(&accepted), None, "{accepted}");
        }
    }

    #[test]
    fn javas_version_is_read_past_what_the_jvm_prints_before_it() {
        for (printed, version) in [
            (
                "openjdk version \"21.0.2\" 2024-01-16\nOpenJDK Runtime Environment\n",
                "openjdk version \"21.0.2\" 2024-01-16",
            ),
            (
                "Picked up JAVA_TOOL_OPTIONS: -Dhttps.proxyHost=proxy\njava version \"1.8.0_391\"\n",
                "java version \"1.8.0_391\"",
            ),
            ("", "version unknown"),
        ] {
            assert_eq!(java_version(printed), version);
        }
    }
}
