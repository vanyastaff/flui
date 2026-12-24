//! `flui inspect`: open the inspector's window beside a running app.
//!
//! The inspector (`tools/flui-inspector`) is a FLUI application, so it is built from the sources of
//! the FLUI that the project depends on: it then speaks the protocol of the project's app.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flui_driver::session::Credentials;
use flui_protocol::launch::{ENDPOINT_ENV, TOKEN_ENV};

use crate::build::util::cargo::metadata_failed;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::ui;

/// What `flui inspect` was asked for.
#[derive(Debug, clap::Args)]
pub(crate) struct InspectArgs {
    /// Session file written by `flui run --agent` (default: the nearest
    /// `target/flui-agent.json`, or FLUI_AGENT_ENDPOINT and FLUI_AGENT_TOKEN)
    #[arg(long, value_name = "FILE")]
    session: Option<PathBuf>,
}

/// Builds the inspector and shows it until its window is closed.
pub(crate) fn execute(args: &InspectArgs) -> CliResult<()> {
    // An app that is not there is said before minutes of compiling, not after.
    let app = crate::agent::find(args.session.as_deref())?;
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
    command.args(["--", "--session"]);
    // A file is read anew by the inspector as the app is started again.
    let file = Credentials::file(args.session.as_deref())
        .map(std::path::absolute)
        .transpose()
        .context("no working directory")?;
    if let Some(file) = &file {
        command.arg(file);
    } else {
        // Not on the command line, which every user of the machine can read.
        command.arg("-").stdin(Stdio::piped());
    }
    ui::step("Opening the inspector; the first time builds it")?;
    ui::debug(format!("running: {command:?}"));
    let mut child = command.spawn().context("cargo did not start")?;
    if let Some(mut stdin) = child.stdin.take() {
        let session = serde_json::to_vec(&app).context("the session is no JSON")?;
        // An inspector that ended before it read this has said why.
        let _ = stdin.write_all(&session);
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
