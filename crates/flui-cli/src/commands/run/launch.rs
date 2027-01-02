//! Building an executable and starting it as `cargo run` would after the same build: cargo's
//! JSON messages read for the executable, the link directories and the compiler's errors, and
//! the library path `cargo run` sets for the process it starts.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use flui_protocol::overlay::Diagnostics;

use crate::build::toolchain::cargo_messages;
use crate::interrupt::Stop;
use crate::process_tree::{End, follow_stdout};

/// What a build that succeeded wrote: the executable it selected and the directories its build
/// scripts link from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BuiltExecutable {
    pub(crate) path: PathBuf,
    pub(crate) linked_paths: Vec<PathBuf>,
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

/// Runs `cmd`, a `cargo build` that selects the executable of the target named `binary`
/// (`--bin`, `--example`), and answers it, `None` when the build reported no executable of that
/// name (a library alone); a build that failed answers its compiler errors, and one that could
/// not run answers none, having said why.
pub(super) fn build(
    cmd: Command,
    binary: &str,
    stop: &Stop,
) -> Result<Option<BuiltExecutable>, Diagnostics> {
    let messages = messages(cmd, stop)?;
    Ok(
        selected(messages.executables, binary).map(|built| BuiltExecutable {
            path: built.path,
            linked_paths: messages.linked_paths,
        }),
    )
}

/// The executable of the target named `binary` among those a build reported: a build reports
/// every executable it wrote or found fresh, so the one the run starts is found by its target,
/// not by its place among them.
fn selected(
    executables: Vec<cargo_messages::BuiltBinary>,
    binary: &str,
) -> Option<cargo_messages::BuiltBinary> {
    executables.into_iter().find(|built| built.name == binary)
}

/// Runs `cmd`, a cargo build command, until `stop`, and answers what its messages reported; a build that
/// failed or was stopped answers its compiler errors, and one that could not run answers none, having said why.
///
/// Cargo writes its messages as JSON, which the run reads for the errors it shows in the app
/// and for what the build wrote, and each message's text is written to stderr as cargo
/// would have written it: in colour on a terminal that takes it.
pub(super) fn messages(
    cmd: Command,
    stop: &Stop,
) -> Result<cargo_messages::BuildMessages, Diagnostics> {
    messages_passing(cmd, &[], stop)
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
    stop: &Stop,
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

    let failed = |why: String| {
        let _ = crate::ui::error(why);
        Err(Diagnostics::new())
    };
    let mut reading = cargo_messages::Reading::default();
    let mut written = Ok(());
    let end = follow_stdout(cmd, stop, |bytes| {
        // What follows a terminal that takes nothing is read and dropped: cargo would wait on a full pipe.
        if written.is_ok() {
            // Locked per message, not for the whole build: the reporter and the watcher log too.
            written = reading.push(bytes, &mut std::io::stderr());
        }
    });
    let read = written.and_then(|()| reading.finish(&mut std::io::stderr()));
    match (read, end) {
        (Ok(messages), Ok(End::Ended(status))) if status.success() => Ok(messages),
        (Ok(messages), Ok(_)) => Err(messages.errors),
        (Err(e), Ok(_)) => failed(format!("failed to read cargo build's messages: {e}")),
        (_, Err(e)) => failed(format!("failed to run cargo build: {e}")),
    }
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
        .stderr(std::process::Stdio::null())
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
        BuiltExecutable, LIBRARY_PATH_VARIABLE, cargo_messages, command, library_path,
        profile_output, selected,
    };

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

    /// The run starts the executable of the target it selected, wherever cargo reports it among
    /// the others the build wrote, and none when the build wrote none of that name.
    #[test]
    fn the_executable_of_the_selected_target_is_the_one_started() {
        let built = |name: &str| cargo_messages::BuiltBinary {
            name: name.to_owned(),
            path: PathBuf::from(format!("/app/target/debug/{name}")),
        };
        for executables in [
            vec![built("app"), built("launcher")],
            vec![built("launcher"), built("app")],
        ] {
            assert_eq!(
                selected(executables, "app").map(|binary| binary.path),
                Some(PathBuf::from("/app/target/debug/app"))
            );
        }
        assert_eq!(selected(vec![built("launcher")], "app"), None);
    }
}
