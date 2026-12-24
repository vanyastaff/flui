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

use sha2::{Digest as _, Sha256};

use crate::build::util::cargo::argument_file;
use crate::build::util::cargo_config;
use crate::proc::run_in_place;
use crate::runner::CargoCommand;

/// The name this program stands in for the compiler under.
const STAND_IN: &str = "flui-counting-rustc";

/// The variable that names the wrapper the project configures itself, which the compiler is still
/// started through.
pub(super) const THROUGH: &str = "FLUI_COUNTING_THROUGH";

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
    /// For a cargo that runs in `directory`. The link to this program is made under `beside`, and
    /// stays there. Cargo knows a compiler by its path, so what this program and the project's
    /// wrapper are is in it: another of either builds the project's crates anew.
    ///
    /// # Errors
    ///
    /// When the link cannot be made, or its path is not Unicode.
    pub(super) fn try_new(directory: &Path, beside: &Path) -> io::Result<Self> {
        let files = cargo_config::files(directory, cargo_config::cargo_home(directory));
        let through = configured(|name| std::env::var_os(name), directory, &files);
        let this = std::env::current_exe()?;
        let link = beside
            .join(identity(&this, through.as_deref())?)
            .join(format!("{STAND_IN}{}", std::env::consts::EXE_SUFFIX));
        place(&this, &link)?;
        let link = link
            .to_str()
            .ok_or_else(|| io::Error::other(format!("{} is not Unicode", link.display())))?;
        Ok(Self {
            configuration: format!("build.rustc-workspace-wrapper={}", toml::Value::from(link)),
            through,
        })
    }

    /// `cargo`, whose workspace's crates count their lines. What it starts itself writes no counts: a
    /// build script is no test, and of the lines a documentation example runs only some would be
    /// told, since rustdoc compiles the example, and what it takes in of the library, without them.
    pub(super) fn compiles_for(&self, cargo: CargoCommand) -> CargoCommand {
        // A library compiled for a link that optimizes it holds no object to read its lines from.
        let cargo = ["dev", "test", "release"]
            .into_iter()
            .fold(cargo, |cargo, profile| {
                let configuration = format!("profile.{profile}.lto=false");
                cargo.arg("--config").arg(configuration)
            });
        let cargo = cargo
            .arg("--config")
            .arg(self.configuration.as_str())
            // It would go before the configuration.
            .without_env(WRAPPER[0])
            .env(COUNTS, if cfg!(windows) { "NUL" } else { "/dev/null" });
        match &self.through {
            Some(wrapper) => cargo.env(THROUGH, wrapper),
            None => cargo.without_env(THROUGH),
        }
    }
}

/// A name for `this` program as it is now, which goes on through `through`.
fn identity(this: &Path, through: Option<&OsStr>) -> io::Result<String> {
    let file = std::fs::metadata(this)?;
    let written = file.modified()?.duration_since(std::time::UNIX_EPOCH);
    let written = written.unwrap_or_default().as_nanos();
    let mut hasher = Sha256::new();
    hasher.update(file.len().to_le_bytes());
    hasher.update(written.to_le_bytes());
    for name in [Some(this.as_os_str()), through] {
        hasher.update([u8::from(name.is_some())]);
        hasher.update(name.unwrap_or_default().as_encoded_bytes());
    }
    let digest: [u8; 32] = hasher.finalize().into();
    let (short, _) = digest.split_first_chunk().unwrap_or((&[0; 8], &[]));
    Ok(format!("{:016x}", u64::from_be_bytes(*short)))
}

/// Makes `link` a link to `this` program where there is none. Another run may do so at the same time,
/// and one may be using it.
fn place(this: &Path, link: &Path) -> io::Result<()> {
    if link.exists() {
        return Ok(());
    }
    let beside = link.parent().unwrap_or(Path::new(""));
    std::fs::create_dir_all(beside)?;
    let made_in = tempfile::Builder::new()
        .prefix("link-")
        .tempdir_in(beside)?;
    let made = made_in.path().join(STAND_IN);
    #[cfg(unix)]
    std::os::unix::fs::symlink(this, &made)?;
    // A user of Windows may make no symbolic link, and a hard one leads to no other volume.
    #[cfg(not(unix))]
    std::fs::hard_link(this, &made).or_else(|_| std::fs::copy(this, &made).map(drop))?;
    match std::fs::rename(made, link) {
        Err(_) if link.exists() => Ok(()),
        placed => placed,
    }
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
    if !is_for_a_build_script && is_of_the_app(&arguments, Path::new("")) {
        command.args(["-C", "instrument-coverage"]);
    }
    run_in_place(command)
}

/// Whether the compiler, started in `directory` with `arguments`, compiles a crate that runs with
/// the app or its tests: a build script and a procedural macro run while cargo builds, and with no
/// crate named the compiler is asked about itself.
fn is_of_the_app(arguments: &[OsString], directory: &Path) -> bool {
    let arguments: Vec<String> = arguments
        .iter()
        .map(|argument| argument.to_string_lossy().into_owned())
        .flat_map(|argument| match argument_file(&argument, directory) {
            Some(Ok(arguments)) => arguments,
            _ => vec![argument],
        })
        .collect();
    let of = |option: &'static str| {
        let after = arguments.iter().zip(arguments.iter().skip(1));
        after.filter_map(move |(name, value)| (name == option).then_some(value.as_str()))
    };
    let Some(name) = of("--crate-name").next() else {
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
        let directory = tempfile::tempdir().expect("a scratch directory");
        let directory = directory.path();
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
            let given: Vec<OsString> = arguments.split(' ').map(OsString::from).collect();
            assert_eq!(is_of_the_app(&given, directory), expected, "{arguments}");
            // As cargo gives them where they are too long for a command line.
            std::fs::write(directory.join("given"), arguments.replace(' ', "\n")).expect("a file");
            assert_eq!(is_of_the_app(&["@given".into()], directory), expected);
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

    /// Cargo keeps what one compiler built from another's, and tells them apart by their paths.
    #[test]
    fn a_link_is_of_one_program_and_one_wrapper() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let this = root.path().join("flui");
        std::fs::write(&this, "one").expect("a file");
        let name = |through: Option<&str>| {
            identity(&this, through.map(OsStr::new)).expect("the file is there")
        };
        let (plain, wrapped) = (name(None), name(Some("wrap")));
        assert_eq!(name(None), plain);
        assert_ne!(plain, wrapped);
        assert_ne!(name(Some("")), plain);
        let link = root.path().join(&plain).join("link");
        for _ in 0..2 {
            place(&this, &link).expect("a link");
            assert_eq!(std::fs::read(&link).expect("it leads to the file"), b"one");
        }
        let beside = link.parent().expect("its directory");
        let made = std::fs::read_dir(beside).expect("a directory").count();
        assert_eq!(made, 1, "nothing is left beside the link");

        std::fs::write(&this, "another").expect("a file");
        assert_ne!(name(None), plain);
    }
}
