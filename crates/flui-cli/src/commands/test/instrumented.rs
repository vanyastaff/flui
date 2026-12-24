//! The project's own crates built so that they count which of their lines run.
//!
//! Cargo starts the compiler of a workspace's crates, and of no other, through the program
//! `RUSTC_WORKSPACE_WRAPPER` names, and keeps what is built so beside what is built without it.
//! `flui` is that program here ([`stand_in_for_the_compiler`]): what the project depends on, FLUI
//! first of all, is not built again and counts nothing.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::build::util::cargo_config;
use crate::proc::run_in_place;
use crate::runner::CargoCommand;

/// The variable that makes this program stand in for the compiler. Its value is the directories
/// cargo builds into, as `PATH` lists directories.
const BUILDS_INTO: &str = "FLUI_TEST_INSTRUMENTED";

/// The variable that names the wrapper the project configures itself, which the compiler is still
/// started through.
const THROUGH: &str = "FLUI_TEST_INSTRUMENTED_THROUGH";

/// The variables cargo takes the wrapper of the workspace's compiler from, the first one first.
const WRAPPER: [&str; 2] = [
    "RUSTC_WORKSPACE_WRAPPER",
    "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
];

/// The variable an instrumented program takes the name of the file it writes its counts to from.
const COUNTS: &str = "LLVM_PROFILE_FILE";

/// This program in the place of the compiler of a workspace.
#[derive(Debug)]
pub(super) struct StandIn {
    this: PathBuf,
    builds_into: OsString,
    /// The wrapper the project configures itself.
    through: Option<OsString>,
}

impl StandIn {
    /// For a cargo that runs in `directory` and builds into `builds_into`.
    ///
    /// # Errors
    ///
    /// When this program cannot be named, or a directory's name holds what separates two.
    pub(super) fn try_new<'a>(
        directory: &Path,
        builds_into: impl Iterator<Item = &'a Path>,
    ) -> std::io::Result<Self> {
        let files = cargo_config::files(directory, cargo_config::cargo_home(directory));
        Ok(Self {
            this: std::env::current_exe()?,
            builds_into: std::env::join_paths(builds_into).map_err(std::io::Error::other)?,
            through: configured(|name| std::env::var_os(name), &files),
        })
    }

    /// `cargo`, whose workspace's crates count their lines.
    pub(super) fn compiles_for(&self, cargo: CargoCommand) -> CargoCommand {
        let cargo = cargo
            .env(WRAPPER[0], &self.this)
            .env(BUILDS_INTO, &self.builds_into);
        match &self.through {
            Some(wrapper) => cargo.env(THROUGH, wrapper),
            None => cargo,
        }
    }
}

/// `cargo`, whose instrumented programs write their counts in `directory`. Several processes of one
/// program share a file, which each adds its counts to as it ends.
pub(super) fn counting_in(cargo: CargoCommand, directory: &Path) -> CargoCommand {
    // `%m` is the program, and one of eight files is taken by the process's number.
    cargo.env(COUNTS, directory.join("%8m.profraw"))
}

/// `cargo`, whose instrumented programs count nothing.
pub(super) fn counting_nothing(cargo: CargoCommand) -> CargoCommand {
    cargo.env(COUNTS, if cfg!(windows) { "NUL" } else { "/dev/null" })
}

/// Takes out of `variables`, those a test program is started with, what made this program stand in
/// for the compiler: a cargo that a test starts builds as this process's would.
pub(super) fn forget_the_stand_in(variables: &mut std::collections::BTreeMap<String, String>) {
    if variables.remove(BUILDS_INTO).is_none() {
        return;
    }
    variables.remove(THROUGH);
    variables.remove(WRAPPER[0]);
    if let Ok(own) = std::env::var(WRAPPER[0]) {
        variables.insert(WRAPPER[0].to_owned(), own);
    }
}

/// The wrapper the project's cargo configuration names for its workspace's compiler: that of the
/// variables `var` tells, then of `files`, the nearest first. An empty name is none.
fn configured(var: impl Fn(&str) -> Option<OsString>, files: &[PathBuf]) -> Option<OsString> {
    if let Some(wrapper) = WRAPPER.into_iter().find_map(var) {
        return (!wrapper.is_empty()).then_some(wrapper);
    }
    files
        .iter()
        .find_map(|file| {
            cargo_config::layers(file).iter().rev().find_map(|layer| {
                let build = layer.table.get("build")?;
                let wrapper = build.get("rustc-workspace-wrapper")?.as_str()?;
                // Cargo reads a path against the directory that holds `.cargo`, and looks a bare name up.
                let root = layer.file.ancestors().nth(2).unwrap_or(Path::new(""));
                Some(if wrapper.contains(std::path::is_separator) {
                    root.join(wrapper).into_os_string()
                } else {
                    wrapper.into()
                })
            })
        })
        .filter(|wrapper| !wrapper.is_empty())
}

/// Runs the compiler cargo named, where cargo started this program in its place; comes back where it
/// did not. A crate of the workspace is compiled to count its lines.
pub(crate) fn stand_in_for_the_compiler() {
    let mut arguments = std::env::args_os().skip(1);
    let (Some(builds_into), Some(program)) = (std::env::var_os(BUILDS_INTO), arguments.next())
    else {
        return;
    };
    // The same cargo may start this program as the runner of the test programs it built.
    if std::env::split_paths(&builds_into).any(|into| Path::new(&program).starts_with(into)) {
        return;
    }
    let mut command = match std::env::var_os(THROUGH) {
        Some(wrapper) => {
            let mut command = Command::new(wrapper);
            command.arg(program);
            command
        }
        None => Command::new(program),
    };
    let arguments: Vec<OsString> = arguments.collect();
    command.args(&arguments);
    if is_of_the_app(&arguments) {
        command.args(["-C", "instrument-coverage"]);
    }
    run_in_place(command)
}

/// Whether the compiler, started with `arguments`, compiles a crate that runs with the app or its
/// tests: a build script and a procedural macro run while cargo builds, and with no crate named the
/// compiler is asked about itself.
fn is_of_the_app(arguments: &[OsString]) -> bool {
    let of = |option: &str| {
        let after = arguments.iter().zip(arguments.iter().skip(1));
        let option = OsString::from(option);
        after.filter_map(move |(name, value)| (*name == option).then_some(value.as_os_str()))
    };
    let Some(name) = of("--crate-name").next().and_then(OsStr::to_str) else {
        return false;
    };
    // Cargo asks what the compiler's target is with a crate of this name.
    let is_named = name != "___" && !name.starts_with("build_script_");
    is_named && !of("--crate-type").any(|kind| kind == "proc-macro")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crate_that_runs_while_cargo_builds_counts_nothing() {
        for (arguments, expected) in [
            (
                "--crate-name app --edition=2024 src/lib.rs --crate-type lib",
                true,
            ),
            (
                "--crate-name app src/main.rs --crate-type bin --emit=link",
                true,
            ),
            ("--crate-name it tests/it.rs --test", true),
            ("--crate-name shapes src/lib.rs --test", true),
            (
                "--crate-name shapes src/lib.rs --crate-type proc-macro",
                false,
            ),
            (
                "--crate-name build_script_build build.rs --crate-type bin",
                false,
            ),
            (
                "- --crate-name ___ --print=file-names --crate-type bin",
                false,
            ),
            ("-vV", false),
        ] {
            let arguments: Vec<OsString> = arguments.split(' ').map(OsString::from).collect();
            assert_eq!(is_of_the_app(&arguments), expected, "{arguments:?}");
        }
    }

    /// The compiler goes on through the wrapper cargo would take, which this one's place hides.
    #[test]
    fn the_projects_own_wrapper_is_the_one_cargo_takes() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let file = |name: &str, wrapper: &str| {
            let file = root.path().join(name).join(".cargo/config.toml");
            std::fs::create_dir_all(file.parent().expect("a parent")).expect("a directory");
            let table = format!("[build]\nrustc-workspace-wrapper = \"{wrapper}\"\n");
            std::fs::write(&file, table).expect("a configuration");
            file
        };
        let near = file("near", "tools/wrap");
        let far = file("far", "wrap");
        let none = file("none", "");
        let in_near = root.path().join("near").join("tools/wrap");
        let set = |name: &'static str, value: &'static str| {
            move |asked: &str| (asked == name).then(|| OsString::from(value))
        };
        let unset = set("", "");
        let files = [near.clone(), far.clone()];

        assert_eq!(configured(unset, &files), Some(in_near.into_os_string()));
        assert_eq!(configured(unset, &[far.clone(), near]), Some("wrap".into()));
        assert_eq!(
            configured(unset, &[none, far]),
            None,
            "an empty name is none"
        );
        assert_eq!(
            configured(set(WRAPPER[1], "mine"), &files),
            Some("mine".into())
        );
        assert_eq!(configured(set(WRAPPER[0], ""), &files), None);
    }
}
