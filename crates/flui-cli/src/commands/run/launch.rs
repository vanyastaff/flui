//! Building an executable and starting it as `cargo run` would after the same build: cargo's
//! JSON messages read for the executable, the link directories and the compiler's errors, and
//! the library path `cargo run` sets for the process it starts.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use flui_protocol::build::Diagnostics;

use crate::build::util::cargo_messages;

/// What a build that succeeded wrote: the executable it selected and the directories its build
/// scripts link from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuiltExecutable {
    pub(crate) path: PathBuf,
    pub(crate) linked_paths: Vec<PathBuf>,
}

/// Which executable a build answers.
#[derive(Debug, Clone, Copy)]
pub(super) enum Executable<'a> {
    /// The one the command selected (`--bin`, `--example`).
    Selected,
    /// The binary of this package and name, of the several packages the command built: the one
    /// `cargo run` of the package would start, as `select_target` chose it.
    Target {
        package: &'a cargo_metadata::PackageId,
        name: &'a str,
    },
}

/// The command that starts `program`, a copy of `built`'s executable, with the library path
/// `cargo run` would set for that executable after `program`'s own directory, which holds the
/// copies of the libraries staged with it (`Staging::stage_with`). Windows searches an
/// executable's directory first whatever the variable says; Linux and macOS search it first
/// because it leads the variable.
pub(super) fn command(
    program: &Path,
    built: &BuiltExecutable,
    toolchain: Option<&Path>,
) -> Command {
    let mut cmd = Command::new(program);
    let (variable, value) = library_path(
        program.parent(),
        &built.linked_paths,
        profile_output(&built.path),
        toolchain,
        std::env::var_os(LIBRARY_PATH_VARIABLE),
    );
    cmd.env(variable, value);
    cmd
}

/// Runs `cmd`, a `cargo build`, and answers the executable it selected, `None` when it selected
/// none (a library alone); a build that failed answers its compiler errors, and one that could
/// not run answers none, having said why.
pub(super) fn build(
    cmd: Command,
    executable: Executable<'_>,
) -> Result<Option<BuiltExecutable>, Diagnostics> {
    let messages = messages(cmd)?;
    Ok(
        choose(messages.executables, executable).map(|path| BuiltExecutable {
            path,
            linked_paths: messages.linked_paths,
        }),
    )
}

/// Runs `cmd`, a cargo build command, and answers what its messages reported; a build that
/// failed answers its compiler errors, and one that could not run answers none, having said why.
///
/// Cargo writes its messages as JSON, which the run reads for the errors it shows in the app
/// and for what the build wrote, and each message's text is written to stderr as cargo
/// would have written it: in colour on a terminal that takes it.
pub(super) fn messages(cmd: Command) -> Result<cargo_messages::BuildMessages, Diagnostics> {
    messages_passing(cmd, &[])
}

/// [`messages`] of a `cargo rustc` command `cmd`, which passes `rustc` to the compiler of its one
/// crate, after the message format.
///
/// # Errors
///
/// As [`messages`].
pub(super) fn messages_passing(
    mut cmd: Command,
    rustc: &[std::ffi::OsString],
) -> Result<cargo_messages::BuildMessages, Diagnostics> {
    // Cargo's own colour switch decides, then the terminal and `NO_COLOR`.
    let colour = match std::env::var("CARGO_TERM_COLOR").as_deref() {
        Ok("always") => true,
        Ok("never") => false,
        _ => {
            std::io::IsTerminal::is_terminal(&std::io::stderr())
                && std::env::var_os("NO_COLOR").is_none_or(|value| value.is_empty())
        }
    };
    cmd.arg(if colour {
        "--message-format=json-diagnostic-rendered-ansi"
    } else {
        "--message-format=json"
    });
    if !rustc.is_empty() {
        cmd.arg("--").args(rustc);
    }
    cmd.stdout(Stdio::piped());

    let failed = |why: String| {
        let _ = crate::ui::error(why);
        Err(Diagnostics::new())
    };
    let mut cargo = match cmd.spawn() {
        Ok(cargo) => cargo,
        Err(e) => return failed(format!("failed to run cargo build: {e}")),
    };
    let stdout = cargo
        .stdout
        .take()
        .expect("BUG: cargo's stdout is piped above");
    let messages = cargo_messages::read(
        std::io::BufReader::new(stdout),
        // Locked per message, not for the whole build: the reporter and the watcher log too.
        &mut std::io::stderr(),
    );
    // A read that stopped early leaves cargo blocked on a full pipe: it is
    // stopped, and reaped whatever the read came to.
    if messages.is_err() {
        let _ = cargo.kill();
    }
    let status = cargo.wait();
    match (messages, status) {
        (Ok(messages), Ok(status)) if status.success() => Ok(messages),
        (Ok(messages), Ok(_)) => Err(messages.errors),
        (Err(e), _) => failed(format!("failed to read cargo build's messages: {e}")),
        (_, Err(e)) => failed(format!("failed to wait for cargo build: {e}")),
    }
}

/// The executable of `built` that `executable` names.
fn choose(built: Vec<cargo_messages::BuiltBinary>, executable: Executable<'_>) -> Option<PathBuf> {
    let mut built = built.into_iter();
    match executable {
        Executable::Selected => built.last(),
        Executable::Target { package, name } => {
            built.find(|binary| binary.package_id == *package && binary.name == name)
        }
    }
    .map(|binary| binary.path)
}

/// The variable the platform's loader searches for dynamic libraries, which `cargo run` sets.
pub(super) const LIBRARY_PATH_VARIABLE: &str = if cfg!(windows) {
    "PATH"
} else if cfg!(target_os = "macos") {
    "DYLD_FALLBACK_LIBRARY_PATH"
} else {
    "LD_LIBRARY_PATH"
};

/// The profile's output directory (`target/debug`) of `executable`: its directory, or that
/// directory's parent for an example, which cargo writes to `target/debug/examples`.
pub(super) fn profile_output(executable: &Path) -> Option<&Path> {
    let directory = executable.parent()?;
    if directory.file_name() == Some(std::ffi::OsStr::new("examples")) {
        directory.parent()
    } else {
        Some(directory)
    }
}

/// The value of [`LIBRARY_PATH_VARIABLE`] the app starts with: the directory `staged` the program
/// runs from, then as `cargo run` builds it: the directories the build scripts link from that
/// lie inside the profile's `output`, its `deps` and itself, the toolchain's libraries for the
/// target (a `-C prefer-dynamic` build links its standard library from there), then what the
/// variable held. On macOS an unset variable keeps the loader's own fallback (`~/lib`,
/// `/usr/local/lib`, `/usr/lib`).
fn library_path(
    staged: Option<&Path>,
    linked_paths: &[PathBuf],
    output: Option<&Path>,
    toolchain: Option<&Path>,
    inherited: Option<OsString>,
) -> (&'static str, OsString) {
    let mut directories: Vec<PathBuf> = staged.map(Path::to_path_buf).into_iter().collect();
    if let Some(output) = output {
        directories.extend(
            linked_paths
                .iter()
                .map(|path| strip_link_kind(path))
                .filter(|path| path.starts_with(output)),
        );
        directories.push(output.join("deps"));
        directories.push(output.to_path_buf());
    }
    directories.extend(toolchain.map(Path::to_path_buf));
    match inherited {
        Some(inherited) => directories.extend(std::env::split_paths(&inherited)),
        None if cfg!(target_os = "macos") => {
            if let Some(home) = std::env::var_os("HOME") {
                directories.push(PathBuf::from(home).join("lib"));
            }
            directories.push(PathBuf::from("/usr/local/lib"));
            directories.push(PathBuf::from("/usr/lib"));
        }
        None => {}
    }
    let value = std::env::join_paths(&directories).unwrap_or_else(|_| {
        // A directory whose name holds the separator cannot be listed: the variable is left
        // as the run found it.
        std::env::var_os(LIBRARY_PATH_VARIABLE).unwrap_or_default()
    });
    (LIBRARY_PATH_VARIABLE, value)
}

/// `path` without the kind a build script names it with (`native=`, `dependency=`, `crate=`,
/// `framework=`, `all=`), as cargo reads `cargo::rustc-link-search`.
fn strip_link_kind(path: &Path) -> PathBuf {
    let stripped = path.to_str().and_then(|text| {
        let (kind, rest) = text.split_once('=')?;
        matches!(
            kind,
            "native" | "dependency" | "crate" | "framework" | "all"
        )
        .then_some(rest)
    });
    stripped.map_or_else(|| path.to_path_buf(), PathBuf::from)
}

/// The toolchain's library directory for the host target (`rustc --print target-libdir`), from
/// the `rustc` cargo runs; `None` when it cannot be read.
pub(super) fn toolchain_libraries() -> Option<PathBuf> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let output = Command::new(rustc)
        .args(["--print", "target-libdir"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let directory = text.trim();
    (!directory.is_empty()).then(|| PathBuf::from(directory))
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use super::{
        BuiltExecutable, Executable, LIBRARY_PATH_VARIABLE, choose, command, library_path,
        profile_output,
    };
    use crate::build::util::cargo_messages::BuiltBinary;

    /// The app's library path is its staged directory, then `cargo run`'s: the link directories
    /// inside the profile's output, its `deps` and itself, the toolchain's, then what the run
    /// inherited; a directory outside the output is not searched. Fails if a library built after
    /// the process started could be found before its staged copy.
    #[test]
    fn the_app_searches_the_libraries_cargo_run_would() {
        let output = Path::new("/app/target/debug");
        let linked = [
            PathBuf::from("native=/app/target/debug/build/sys-1/out"),
            PathBuf::from("native=/opt/vendor/lib"),
            PathBuf::from("/app/target/debug/build/bare-2/out"),
        ];
        let inherited = std::env::join_paths([Path::new("/inherited")]).expect("a path list");
        let (variable, value) = library_path(
            Some(Path::new("/app/target/debug/flui-run/1/abc")),
            &linked,
            Some(output),
            Some(Path::new("/toolchain/lib")),
            Some(inherited),
        );
        assert_eq!(variable, LIBRARY_PATH_VARIABLE);
        let searched = std::env::split_paths(&value).collect::<Vec<PathBuf>>();
        assert_eq!(
            searched,
            [
                PathBuf::from("/app/target/debug/flui-run/1/abc"),
                PathBuf::from("/app/target/debug/build/sys-1/out"),
                PathBuf::from("/app/target/debug/build/bare-2/out"),
                PathBuf::from("/app/target/debug/deps"),
                PathBuf::from("/app/target/debug"),
                PathBuf::from("/toolchain/lib"),
                PathBuf::from("/inherited"),
            ]
        );
    }

    /// A staged copy starts with its own directory first on the library path, before the build
    /// output its executable came from, so a library staged beside it is the one loaded. Fails if
    /// the command searches the build output first.
    #[test]
    fn a_staged_copy_loads_the_libraries_staged_beside_it() {
        let built = BuiltExecutable {
            path: PathBuf::from("/app/target/debug/launcher"),
            linked_paths: Vec::new(),
        };
        let copy = Path::new("/app/target/debug/flui-run/1/abc/launcher");
        let cmd = command(copy, &built, None);
        let value = cmd
            .get_envs()
            .find(|(name, _)| *name == LIBRARY_PATH_VARIABLE)
            .and_then(|(_, value)| value)
            .expect("the command sets the library path");
        assert_eq!(
            std::env::split_paths(value).next(),
            Some(PathBuf::from("/app/target/debug/flui-run/1/abc")),
        );
    }

    /// An example's executable sits one directory below its profile's output.
    #[test]
    fn an_example_runs_from_below_its_profile_output() {
        assert_eq!(
            profile_output(Path::new("/app/target/debug/app")),
            Some(Path::new("/app/target/debug"))
        );
        assert_eq!(
            profile_output(Path::new("/app/target/debug/examples/demo")),
            Some(Path::new("/app/target/debug"))
        );
    }

    /// A worker build of two packages starts the host's binary, as `select_target` chose it
    /// for `cargo run -p host`, whatever order cargo reported the binaries in: not a binary of
    /// the worker, nor another of the host's. Fails if the run starts the last binary any package
    /// built.
    #[test]
    fn the_host_package_s_binary_is_the_one_started() {
        let package = |repr: &str| cargo_metadata::PackageId {
            repr: repr.to_owned(),
        };
        let host = package("path+file:///app/host#0.1.0");
        let worker = package("path+file:///app/worker#0.1.0");
        let binary = |package: &cargo_metadata::PackageId, name: &str, file: &str| BuiltBinary {
            package_id: package.clone(),
            name: name.to_owned(),
            path: PathBuf::from("/target/debug").join(file),
        };
        let built = vec![
            binary(&host, "app", "host-app"),
            binary(&host, "helper", "host-helper"),
            binary(&worker, "app", "worker-app"),
        ];
        assert_eq!(
            choose(
                built.clone(),
                Executable::Target {
                    package: &host,
                    name: "app"
                }
            ),
            Some(PathBuf::from("/target/debug/host-app")),
        );
        assert_eq!(
            choose(
                built.clone(),
                Executable::Target {
                    package: &host,
                    name: "missing"
                }
            ),
            None,
            "a build of no such binary"
        );
        assert_eq!(
            choose(built, Executable::Selected),
            Some(PathBuf::from("/target/debug/worker-app")),
            "a selected executable is the last one built"
        );
    }
}
