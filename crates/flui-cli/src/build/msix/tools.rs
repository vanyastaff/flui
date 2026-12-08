//! The tools that make a package: `makeappx` or `makemsix`, which pack a
//! layout, and `signtool`, which signs it, each run under a deadline.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::identity::Architecture;
use super::signing::Signer;
use crate::build::error::{BuildError, BuildResult};

/// How long `makeappx` or `makemsix` may take to pack the layout.
const PACK_DEADLINE: Duration = Duration::from_secs(600);
/// How long `signtool` may take to sign the package.
const SIGN_DEADLINE: Duration = Duration::from_secs(300);

/// Where a host finds the packaging tools: its `PATH`, and on Windows the
/// Windows SDK's `bin` directories under `%ProgramFiles(x86)%`.
#[derive(Debug, Clone)]
pub(crate) struct ToolSearch {
    /// Whether the host is Windows.
    pub(crate) windows: bool,
    /// The host's `PATH`.
    pub(crate) path: Option<OsString>,
    /// `%ProgramFiles(x86)%`, read only on a Windows host: another host
    /// has no Windows SDK to find under it.
    pub(crate) program_files_x86: Option<OsString>,
    /// The host's architecture, which picks the SDK's `bin` directory.
    pub(crate) host_architecture: Architecture,
}

impl ToolSearch {
    /// Where this process finds the tools.
    #[must_use]
    pub(crate) fn of_this_host() -> Self {
        Self {
            windows: cfg!(windows),
            path: std::env::var_os("PATH"),
            program_files_x86: if cfg!(windows) {
                std::env::var_os("ProgramFiles(x86)")
            } else {
                None
            },
            host_architecture: match std::env::consts::ARCH {
                "aarch64" => Architecture::Arm64,
                "x86" => Architecture::X86,
                _ => Architecture::X64,
            },
        }
    }

    /// The SDK `bin` directories whose tools run on the host, in the order
    /// they are preferred: an arm64 host runs the x64 tools emulated when
    /// no SDK has arm64 ones.
    fn sdk_architectures(&self) -> &'static [&'static str] {
        match self.host_architecture {
            Architecture::Arm64 => &["arm64", "x64"],
            Architecture::X64 => &["x64"],
            Architecture::X86 => &["x86"],
        }
    }

    /// The Windows SDK's `tool` (`makeappx`, `signtool`): on `PATH`, else in
    /// the highest SDK version that has it for the first of the host's
    /// [`sdk_architectures`](Self::sdk_architectures) any version has it for.
    pub(super) fn windows_sdk_tool(&self, tool: &str) -> Option<PathBuf> {
        self.on_path(tool).or_else(|| {
            let bin = Path::new(self.program_files_x86.as_deref()?)
                .join("Windows Kits")
                .join("10")
                .join("bin");
            let versions: Vec<(Vec<u32>, PathBuf)> = std::fs::read_dir(bin)
                .ok()?
                .filter_map(Result::ok)
                .filter_map(|entry| Some((sdk_version(&entry.file_name())?, entry.path())))
                .collect();
            let executable = format!("{tool}.exe");
            self.sdk_architectures().iter().find_map(|architecture| {
                versions
                    .iter()
                    .filter_map(|(version, dir)| {
                        let path = dir.join(architecture).join(&executable);
                        path.is_file().then_some((version, path))
                    })
                    .max_by(|(a, _), (b, _)| a.cmp(b))
                    .map(|(_, path)| path)
            })
        })
    }

    /// `tool` on `PATH`.
    pub(super) fn on_path(&self, tool: &str) -> Option<PathBuf> {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        which::which_in(tool, self.path.as_deref(), cwd).ok()
    }
}

/// The parts of an SDK version directory's name (`10.0.26100.0`), compared
/// as numbers; `None` for a directory that is not one.
fn sdk_version(name: &OsStr) -> Option<Vec<u32>> {
    name.to_str()?
        .split('.')
        .map(|part| part.parse::<u32>().ok())
        .collect::<Option<Vec<u32>>>()
}

/// The tool that packs a layout into an `.msix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Packager {
    /// The Windows SDK's `makeappx`, on a Windows host.
    MakeAppx(PathBuf),
    /// `makemsix` from Microsoft's msix-packaging tools, on any other host.
    MakeMsix(PathBuf),
}

impl Packager {
    /// The packager `search` finds: `makeappx` on a Windows host, `makemsix`
    /// on any other; `None` when it finds none.
    #[must_use]
    pub(crate) fn find(search: &ToolSearch) -> Option<Self> {
        if search.windows {
            search.windows_sdk_tool("makeappx").map(Self::MakeAppx)
        } else {
            search.on_path("makemsix").map(Self::MakeMsix)
        }
    }

    /// The arguments that pack `layout` into `package`, replacing it.
    #[must_use]
    pub(crate) fn args(&self, layout: &Path, package: &Path) -> Vec<OsString> {
        let (leading, package_flag): (&[&str], &str) = match self {
            Self::MakeAppx(_) => (&["pack", "/o", "/d"], "/p"),
            Self::MakeMsix(_) => (&["pack", "-d"], "-p"),
        };
        let mut args: Vec<OsString> = leading.iter().map(OsString::from).collect();
        args.push(layout.as_os_str().to_owned());
        args.push(OsString::from(package_flag));
        args.push(package.as_os_str().to_owned());
        args
    }

    fn program(&self) -> &Path {
        match self {
            Self::MakeAppx(path) | Self::MakeMsix(path) => path,
        }
    }
}

/// Pack `layout` into `package` with `packager`, under [`PACK_DEADLINE`].
///
/// # Errors
///
/// [`BuildError::CommandFailed`] when the packager cannot start, fails, runs
/// past its deadline or writes no package.
pub(super) fn pack(packager: &Packager, layout: &Path, package: &Path) -> BuildResult<()> {
    let args = packager.args(layout, package);
    let shown = rendered(packager.program(), &args);
    run_tool(packager.program(), &args, &shown, None, PACK_DEADLINE)?;
    if package.is_file() {
        Ok(())
    } else {
        Err(BuildError::CommandFailed {
            command: shown,
            exit_code: 0,
            stderr: format!("it wrote no package at {}", package.display()),
        })
    }
}

/// Sign `package` with `signtool` as `signer` decided, under
/// [`SIGN_DEADLINE`]. Run on a Windows host alone: a Linux host may have an
/// unrelated tool of the same name (NSS's), and [`Signer::resolve`] refuses
/// a key there.
///
/// # Errors
///
/// [`BuildError::CommandFailed`] when `signtool` cannot start, fails or runs
/// past its deadline; no message carries the password.
pub(super) fn sign(signtool: &Path, signer: &Signer, package: &Path) -> BuildResult<()> {
    let (args, shown_args) = signer.signtool_args(package);
    let shown = rendered(signtool, &shown_args);
    run_tool(
        signtool,
        &args,
        &shown,
        signer.password().map(super::signing::Password::as_os_str),
        SIGN_DEADLINE,
    )
}

/// `program` and `args` as one line, for a message.
fn rendered(program: &Path, args: &[OsString]) -> String {
    std::iter::once(program.as_os_str())
        .chain(args.iter().map(OsString::as_os_str))
        .map(OsStr::to_string_lossy)
        .collect::<Vec<_>>()
        .join(" ")
}

/// Run `program` with `args` under `deadline`; a failure is reported as
/// `shown`, with what the tool printed (`makeappx` prints its errors on
/// stdout), `secret` cut from it wherever the tool echoed it.
fn run_tool(
    program: &Path,
    args: &[OsString],
    shown: &str,
    secret: Option<&OsStr>,
    deadline: Duration,
) -> BuildResult<()> {
    crate::ui::debug(format!("running: {shown}"));
    let output = crate::proc::output_with_timeout(Command::new(program).args(args), deadline)
        .map_err(|error| BuildError::CommandFailed {
            command: shown.to_owned(),
            exit_code: -1,
            stderr: error.to_string(),
        })?;
    if output.status.success() {
        return Ok(());
    }
    let mut printed = [output.stdout, output.stderr]
        .iter()
        .map(|stream| String::from_utf8_lossy(stream).trim().to_owned())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    if let Some(secret) = secret.map(OsStr::to_string_lossy)
        && !secret.is_empty()
    {
        printed = printed.replace(secret.as_ref(), "<password>");
    }
    Err(BuildError::CommandFailed {
        command: shown.to_owned(),
        exit_code: output.status.code().unwrap_or(-1),
        stderr: printed,
    })
}
