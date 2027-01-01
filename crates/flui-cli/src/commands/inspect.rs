//! `flui inspect`: open the inspector's window beside a running app, or with a trace of a session or a
//! saved time line.
//!
//! The inspector (`tools/flui-inspector`) is a FLUI application, so it is built from the sources of
//! the FLUI that the project depends on: it then speaks the protocol of the project's app.

use std::ffi::OsStr;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flui_driver::session::Credentials;
use flui_driver::time_line::TimeLine;
use flui_protocol::launch::{ENDPOINT_ENV, TOKEN_ENV};

use crate::build::toolchain::cargo::metadata_failed;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::ui;

/// What `flui inspect` was asked for.
#[derive(Debug, clap::Args)]
pub(crate) struct InspectArgs {
    /// Session file written by `flui run --agent` (default: the nearest
    /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
    #[arg(long, value_name = "FILE")]
    session: Option<PathBuf>,

    /// Go through the steps of this trace in place of a running app: the window before and after
    /// each, and what the step changed
    #[arg(long, value_name = "DIR", conflicts_with = "session")]
    trace: Option<PathBuf>,

    /// Show the time line that the inspector saved to this file, in place of a running app
    #[arg(long, value_name = "FILE", conflicts_with_all = ["session", "trace"])]
    profile: Option<PathBuf>,
}

/// Builds the inspector and shows it until its window is closed.
pub(crate) fn execute(args: &InspectArgs) -> CliResult<()> {
    // What is not there is said before minutes of compiling, not after.
    if let Some(dir) = &args.trace {
        super::drive::trace::open(dir)?;
        let dir = std::path::absolute(dir).context("no working directory")?;
        return show("--trace", dir.as_os_str(), None);
    }
    if let Some(file) = &args.profile {
        TimeLine::open(file).context("no time line to show")?;
        let file = std::path::absolute(file).context("no working directory")?;
        return show("--profile", file.as_os_str(), None);
    }
    let app = crate::agent::find(args.session.as_deref())?;
    let file = Credentials::file(args.session.as_deref())
        .map(std::path::absolute)
        .transpose()
        .context("no working directory")?;
    // A file is read anew by the inspector as the app is started again. What the environment names
    // is not told on the command line, which every user of the machine can read.
    match file {
        Some(file) => show("--session", file.as_os_str(), None),
        None => show("--session", OsStr::new("-"), Some(&app)),
    }
}

/// Builds the inspector of the project around the working directory and shows it with the `value` of
/// its option `flag`; `told` is what it reads from its standard input.
fn show(flag: &str, value: &OsStr, told: Option<&Credentials>) -> CliResult<()> {
    let inspector = Inspector::of_project(Path::new("."))?;
    let mut command = Command::new("cargo");
    command
        .args(["run", "--manifest-path"])
        .arg(&inspector.manifest)
        .arg("--target-dir")
        .arg(&inspector.target_dir)
        // The toolchain and the cargo settings FLUI is built with are its own.
        .current_dir(&inspector.flui)
        // A debug build of a FLUI app serves its agent where these say, and the inspector is one.
        .env_remove(ENDPOINT_ENV)
        .env_remove(TOKEN_ENV);
    if inspector.is_locked {
        command.arg("--locked");
    }
    command.args(["--", flag]).arg(value);
    if told.is_some() {
        command.stdin(Stdio::piped());
    }
    ui::step("Opening the inspector; the first time builds it")?;
    ui::debug(format!("running: {command:?}"));
    let mut child = command.spawn().context("cargo did not start")?;
    if let Some((mut stdin, told)) = child.stdin.take().zip(told) {
        let told = serde_json::to_vec(told).context("the session is no JSON")?;
        // An inspector that ended before it read this has said why.
        let _ = stdin.write_all(&told);
    }
    let status = child.wait().context("the inspector was lost")?;
    if status.success() {
        return Ok(());
    }
    Err(CliError::CommandFailed {
        context: "the inspector".to_owned(),
        exit_code: status.code(),
    })
}

/// Where the inspector of a project is built from and into.
#[derive(Debug)]
struct Inspector {
    /// The FLUI checkout.
    flui: PathBuf,
    manifest: PathBuf,
    target_dir: PathBuf,
    /// Whether the checkout is cargo's own, whose lock file stays as it is.
    is_locked: bool,
}

impl Inspector {
    /// The inspector in the FLUI sources that the project at `dir` depends on.
    ///
    /// # Errors
    ///
    /// The directory is in no project, or cargo has no FLUI checkout for it.
    fn of_project(dir: &Path) -> CliResult<Self> {
        let metadata = crate::dependency_skills::metadata(dir).map_err(metadata_failed)?;
        // Every FLUI app depends on this crate, whichever of the others it names itself.
        let package = metadata
            .packages
            .iter()
            .find(|package| package.name.as_str() == "flui-view")
            .ok_or_else(|| CliError::NotFluiProject {
                reason: "nothing here depends on FLUI".to_owned(),
            })?;
        let (flui, manifest) = package
            .manifest_path
            .ancestors()
            .skip(1)
            .map(|root| (root, root.join("tools/flui-inspector/Cargo.toml")))
            .find(|(_, manifest)| manifest.is_file())
            .ok_or_else(|| {
                CliError::Missing(format!(
                    "the inspector is built from FLUI's sources, and {} holds none: depend on \
                     `flui` by `git` or `path`",
                    package.manifest_path
                ))
            })?;
        // The build of FLUI's own examples has most of the inspector already; another project's was
        // made with other features and settings, and `flui run` waits for the lock of its directory.
        let target_dir = if flui == metadata.workspace_root {
            metadata.target_directory.clone()
        } else {
            metadata.target_directory.join("flui-inspector")
        };
        Ok(Self {
            flui: flui.into(),
            manifest: manifest.into(),
            target_dir: target_dir.into(),
            is_locked: package.source.is_some(),
        })
    }
}
