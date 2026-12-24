//! The project's own crates built so that they count which of their lines run.
//!
//! Cargo starts the compiler of a workspace's crates, and of no other, through the program
//! `build.rustc-workspace-wrapper` names, and keeps what is built so beside what is built without
//! it. `flui` is that program here ([`stand_in_for_the_compiler`]): what the project depends on,
//! FLUI first of all, is not built again and counts nothing.
//!
//! It knows itself in that place by the name it is started under, that of a link to it, and the link
//! is named to this one cargo alone: a cargo or a `flui` that a test starts works as the user's does.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::build::util::cargo_config;
use crate::proc::run_in_place;
use crate::runner::CargoCommand;

/// The name this program stands in for the compiler under.
const STAND_IN: &str = "flui-counting-rustc";

/// The variable that names the wrapper the project configures itself, which the compiler is still
/// started through.
const THROUGH: &str = "FLUI_COUNTING_THROUGH";

/// The variables cargo takes the wrapper of the workspace's compiler from, the first one first.
const WRAPPER: [&str; 2] = [
    "RUSTC_WORKSPACE_WRAPPER",
    "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
];

/// The variable an instrumented program takes the name of the file it writes its counts to from.
pub(super) const COUNTS: &str = "LLVM_PROFILE_FILE";

/// This program in the place of the compiler of a workspace.
#[derive(Debug)]
pub(super) struct StandIn {
    /// What tells a cargo of it.
    configuration: String,
    /// The wrapper the project configures itself.
    through: Option<OsString>,
}

impl StandIn {
    /// For a cargo that runs in `directory`. The link to this program is made in `beside`, and stays
    /// there: cargo builds anew what another compiler built.
    ///
    /// # Errors
    ///
    /// When the link cannot be made, or its path is not Unicode.
    pub(super) fn try_new(directory: &Path, beside: &Path) -> io::Result<Self> {
        let link = beside.join(format!("{STAND_IN}{}", std::env::consts::EXE_SUFFIX));
        place(&std::env::current_exe()?, &link)?;
        let link = link
            .to_str()
            .ok_or_else(|| io::Error::other(format!("{} is not Unicode", link.display())))?;
        let files = cargo_config::files(directory, cargo_config::cargo_home(directory));
        Ok(Self {
            configuration: format!("build.rustc-workspace-wrapper={}", toml::Value::from(link)),
            through: configured(|name| std::env::var_os(name), directory, &files),
        })
    }

    /// `cargo`, whose workspace's crates count their lines. What it starts itself writes no counts: a
    /// build script is no test, and of the lines a documentation example runs only some would be
    /// told, since rustdoc compiles the example, and what it takes in of the library, without them.
    pub(super) fn compiles_for(&self, cargo: CargoCommand) -> CargoCommand {
        let cargo = cargo
            .arg("--config")
            .arg(self.configuration.as_str())
            // It would go before the configuration.
            .without_env(WRAPPER[0])
            .env(COUNTS, if cfg!(windows) { "NUL" } else { "/dev/null" });
        match &self.through {
            Some(wrapper) => cargo.env(THROUGH, wrapper),
            None => cargo,
        }
    }
}

/// Makes `link` a link to `this` program where it is not. It is replaced whole, since another run may
/// be using it.
fn place(this: &Path, link: &Path) -> io::Result<()> {
    if is_link_to(this, link) {
        return Ok(());
    }
    let beside = link.parent().unwrap_or(Path::new(""));
    let made_in = tempfile::Builder::new()
        .prefix("link-")
        .tempdir_in(beside)?;
    let made = made_in.path().join(STAND_IN);
    #[cfg(unix)]
    std::os::unix::fs::symlink(this, &made)?;
    // A user of Windows may make no symbolic link, and a hard one leads to no other volume.
    #[cfg(not(unix))]
    std::fs::hard_link(this, &made).or_else(|_| std::fs::copy(this, &made).map(drop))?;
    std::fs::rename(made, link)
}

#[cfg(unix)]
fn is_link_to(this: &Path, link: &Path) -> bool {
    std::fs::read_link(link).is_ok_and(|named| named == this)
}

/// A copy keeps the time of what it is of.
#[cfg(not(unix))]
fn is_link_to(this: &Path, link: &Path) -> bool {
    let of = |file: &Path| {
        let of = std::fs::metadata(file).ok()?;
        Some((of.len(), of.modified().ok()?))
    };
    of(link).is_some_and(|link| of(this) == Some(link))
}

/// The wrapper the project's cargo configuration names for its workspace's compiler, for a cargo
/// that runs in `directory`: that of the variables `var` tells, then of `files`, the nearest first.
/// An empty name is none.
fn configured(
    var: impl Fn(&str) -> Option<OsString>,
    directory: &Path,
    files: &[PathBuf],
) -> Option<OsString> {
    // Cargo looks a bare name up, and reads a path against where it is named.
    let named_in = |root: &Path, wrapper: OsString| {
        let is_path = wrapper.to_string_lossy().contains(std::path::is_separator);
        if is_path {
            root.join(wrapper).into_os_string()
        } else {
            wrapper
        }
    };
    let from_files = || {
        files.iter().find_map(|file| {
            cargo_config::layers(file).iter().rev().find_map(|layer| {
                let build = layer.table.get("build")?;
                let wrapper = build.get("rustc-workspace-wrapper")?.as_str()?;
                // The directory that holds `.cargo`.
                let root = layer.file.ancestors().nth(2).unwrap_or(Path::new(""));
                Some(named_in(root, wrapper.into()))
            })
        })
    };
    WRAPPER
        .into_iter()
        .find_map(var)
        .map(|wrapper| named_in(directory, wrapper))
        .or_else(from_files)
        .filter(|wrapper| !wrapper.is_empty())
}

/// Runs the compiler cargo named, where cargo started this program in its place; comes back where it
/// did not. A crate of the workspace is compiled to count its lines.
pub(crate) fn stand_in_for_the_compiler() {
    let mut arguments = std::env::args_os();
    let is_in_its_place = arguments
        .next()
        .is_some_and(|name| Path::new(&name).file_stem() == Some(OsStr::new(STAND_IN)));
    let Some(program) = arguments.next().filter(|_| is_in_its_place) else {
        return;
    };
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
    // Cargo hands a build script the wrapper too: what the script compiles, for another system it
    // may be, is not the app. This variable is set for build scripts alone.
    let is_for_a_build_script = std::env::var_os("CARGO_CFG_TARGET_ARCH").is_some();
    if !is_for_a_build_script && is_of_the_app(&arguments) {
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

        let of = |var: &dyn Fn(&str) -> Option<OsString>, files: &[PathBuf]| {
            configured(var, Path::new("here"), files)
        };

        assert_eq!(of(&unset, &files), Some(in_near.into_os_string()));
        assert_eq!(of(&unset, &[far.clone(), near]), Some("wrap".into()));
        assert_eq!(of(&unset, &[none, far]), None, "an empty name is none");
        assert_eq!(of(&set(WRAPPER[1], "mine"), &files), Some("mine".into()));
        assert_eq!(of(&set(WRAPPER[0], ""), &files), None);
        // Cargo reads a variable's path against its own directory, which is not the compiler's.
        let in_here = Path::new("here").join("./wrap").into_os_string();
        assert_eq!(of(&set(WRAPPER[0], "./wrap"), &files), Some(in_here));
    }

    /// A link that leads elsewhere, as an earlier `flui` left it, is made anew; one in place stays.
    #[test]
    fn the_link_leads_to_this_program() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let program = |name: &str| {
            let program = root.path().join(name);
            std::fs::write(&program, name).expect("a file");
            program
        };
        let (earlier, this) = (program("earlier"), program("this one"));
        let link = root.path().join("link");
        for of in [&earlier, &this, &this] {
            place(of, &link).expect("a link");
            let read = std::fs::read(&link).expect("it leads to a file");
            assert_eq!(read, std::fs::read(of).expect("the file"));
        }
        let left = std::fs::read_dir(root.path()).expect("a directory").count();
        assert_eq!(left, 3, "nothing is left beside the link");
    }
}
