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
pub(super) struct BuiltExecutable {
    pub(super) path: PathBuf,
    pub(super) linked_paths: Vec<PathBuf>,
}

/// Which executable a build answers, as `cargo run` chooses it.
#[derive(Debug, Clone, Copy)]
pub(super) enum Executable<'a> {
    /// The one the command selected (`--bin`, `--example`).
    Selected,
    /// The binary of the package named so, of the several packages the command built: its only
    /// binary, or the one its manifest names `default-run`.
    OfPackage(&'a str),
}

/// The command that starts `program`, a copy of `built`'s executable, with the library path
/// `cargo run` would set for that executable.
pub(super) fn command(
    program: &Path,
    built: &BuiltExecutable,
    toolchain: Option<&Path>,
) -> Command {
    let mut cmd = Command::new(program);
    let (variable, value) = library_path(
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
///
/// Cargo writes its messages as JSON, which the run reads for the errors it shows in the app
/// and for the executable it starts, and each message's text is written to stderr as cargo
/// would have written it: in colour on a terminal that takes it.
pub(super) fn build(
    mut cmd: Command,
    executable: Executable<'_>,
) -> Result<Option<BuiltExecutable>, Diagnostics> {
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
        (Ok(messages), Ok(status)) if status.success() => {
            match choose(messages.executables, executable) {
                Ok(Some(path)) => Ok(Some(BuiltExecutable {
                    path,
                    linked_paths: messages.linked_paths,
                })),
                Ok(None) => Ok(None),
                Err(why) => failed(why),
            }
        }
        (Ok(messages), Ok(_)) => Err(messages.errors),
        (Err(e), _) => failed(format!("failed to read cargo build's messages: {e}")),
        (_, Err(e)) => failed(format!("failed to wait for cargo build: {e}")),
    }
}

/// The executable of `built` that `executable` names, as `cargo run` would choose it; an error
/// says why none can be, as `cargo run` refuses a package of several binaries none of which is
/// its `default-run`.
fn choose(
    built: Vec<cargo_messages::BuiltBinary>,
    executable: Executable<'_>,
) -> Result<Option<PathBuf>, String> {
    let package = match executable {
        Executable::Selected => return Ok(built.into_iter().last().map(|binary| binary.path)),
        Executable::OfPackage(package) => package,
    };
    let mut default_run = None;
    let mut candidates = Vec::new();
    for binary in built {
        let read = read_package(&binary.manifest_path)?;
        if read.name == package {
            default_run = read.default_run;
            candidates.push(binary);
        }
    }
    if let [only] = candidates.as_slice() {
        return Ok(Some(only.path.clone()));
    }
    if candidates.is_empty() {
        return Ok(None);
    }
    let Some(default_run) = default_run else {
        return Err(format!(
            "package `{package}` has several binaries: name the one to run with `default-run` \
             in its Cargo.toml"
        ));
    };
    candidates
        .into_iter()
        .find(|binary| binary.name == default_run)
        .map(|binary| Some(binary.path))
        .ok_or_else(|| {
            format!("package `{package}` built no binary named `{default_run}`, its `default-run`")
        })
}

/// The `[package]` fields of a manifest that choose its binary.
struct PackageFields {
    name: String,
    default_run: Option<String>,
}

fn read_package(manifest: &Path) -> Result<PackageFields, String> {
    let text = std::fs::read_to_string(manifest)
        .map_err(|e| format!("failed to read {}: {e}", manifest.display()))?;
    let table = text
        .parse::<toml::Table>()
        .map_err(|e| format!("failed to parse {}: {e}", manifest.display()))?;
    let package = table.get("package").and_then(toml::Value::as_table);
    let field = |name: &str| {
        package
            .and_then(|package| package.get(name))
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    let name = field("name").ok_or_else(|| format!("{} names no package", manifest.display()))?;
    Ok(PackageFields {
        name,
        default_run: field("default-run"),
    })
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

/// The value of [`LIBRARY_PATH_VARIABLE`] the app starts with, as `cargo run` builds it: the
/// directories the build scripts link from that lie inside the profile's `output`, its `deps`
/// and itself, the toolchain's libraries for the target (a `-C prefer-dynamic` build links its
/// standard library from there), then what the variable held. On macOS an unset variable keeps
/// the loader's own fallback (`~/lib`, `/usr/local/lib`, `/usr/lib`).
fn library_path(
    linked_paths: &[PathBuf],
    output: Option<&Path>,
    toolchain: Option<&Path>,
    inherited: Option<OsString>,
) -> (&'static str, OsString) {
    let mut directories = Vec::new();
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

    use super::{Executable, LIBRARY_PATH_VARIABLE, choose, library_path, profile_output};
    use crate::build::util::cargo_messages::BuiltBinary;

    /// The app's library path is `cargo run`'s: the link directories inside the profile's output
    /// first, its `deps` and itself, the toolchain's, then what the run inherited; a directory
    /// outside the output is not searched.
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
                PathBuf::from("/app/target/debug/build/sys-1/out"),
                PathBuf::from("/app/target/debug/build/bare-2/out"),
                PathBuf::from("/app/target/debug/deps"),
                PathBuf::from("/app/target/debug"),
                PathBuf::from("/toolchain/lib"),
                PathBuf::from("/inherited"),
            ]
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

    /// A worker build of two packages starts the host package's binary, as `cargo run -p host`
    /// would: its only one, whatever order cargo reported the binaries in, or its `default-run`
    /// among several, and a package of several without one is refused. Fails if the run starts
    /// the last binary any package built.
    #[test]
    fn the_host_package_s_binary_is_the_one_started() {
        let temp = tempfile::tempdir().expect("fixture dir");
        let manifest = |package: &str, extra: &str| {
            let path = temp.path().join(package).join("Cargo.toml");
            std::fs::create_dir_all(path.parent().expect("a package directory")).expect("dir");
            std::fs::write(
                &path,
                format!("[package]\nname = \"{package}\"\nversion = \"0.1.0\"\n{extra}"),
            )
            .expect("manifest");
            path
        };
        let binary = |manifest: &Path, name: &str| BuiltBinary {
            manifest_path: manifest.to_path_buf(),
            name: name.to_owned(),
            path: PathBuf::from("/target/debug").join(name),
        };
        let host = manifest("host", "");
        let worker = manifest("worker", "");
        let tool = binary(&worker, "tool");
        let started = choose(
            vec![binary(&host, "host"), tool.clone()],
            Executable::OfPackage("host"),
        );
        assert_eq!(started, Ok(Some(PathBuf::from("/target/debug/host"))));
        assert_eq!(
            choose(vec![tool.clone()], Executable::Selected),
            Ok(Some(tool.path.clone())),
            "a selected executable is the one built"
        );
        assert_eq!(
            choose(vec![tool], Executable::OfPackage("host")),
            Ok(None),
            "a build of no host binary"
        );

        let several = manifest("several", "default-run = \"app\"\n");
        let started = choose(
            vec![binary(&several, "app"), binary(&several, "helper")],
            Executable::OfPackage("several"),
        );
        assert_eq!(started, Ok(Some(PathBuf::from("/target/debug/app"))));
        let ambiguous = manifest("ambiguous", "");
        let refused = choose(
            vec![binary(&ambiguous, "app"), binary(&ambiguous, "helper")],
            Executable::OfPackage("ambiguous"),
        );
        assert!(
            refused
                .as_ref()
                .is_err_and(|why| why.contains("default-run")),
            "{refused:?}"
        );
    }
}
