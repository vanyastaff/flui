//! `flui` in the place of the compiler cargo starts.
//!
//! Cargo starts the compiler through a program its configuration names: one for the crates of a
//! workspace (`build.rustc-workspace-wrapper`), one for every crate (`build.rustc-wrapper`). `flui`
//! is that program where it needs of the compiler what no flag gives ([`Role`]).
//!
//! It knows itself in that place by the name it is started under, that of a link to it, and the link
//! is named to this one cargo alone: a cargo or a `flui` that a test starts works as the user's does.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest as _, Sha256};

use crate::build::toolchain::cargo::argument_file;
use crate::build::toolchain::cargo_config;
use crate::proc::run_in_place;
use crate::runner::CargoCommand;

/// What cargo has the compiler tell a crate by starts with this, after `-C`.
const METADATA: &str = "metadata=";

/// What this program makes of the compiler's work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Role {
    /// The workspace's own crates count which of their lines run. Cargo keeps what is built so
    /// beside what is built without it: what the project depends on, FLUI first of all, is not built
    /// again and counts nothing.
    CountingLines,
    /// Every crate of the app is known to the compiler by its package alone.
    ///
    /// A profile tells functions apart by their symbols, and a symbol holds what cargo has the
    /// compiler tell a crate by (`-C metadata`): the features of the crate and of all it depends on
    /// among it. The tests of an app link FLUI with the features of its testing kit, so by cargo's
    /// names no function of FLUI they ran is one of the app's, and the compiler passes over the whole
    /// profile without a word.
    NamingCrates,
}

impl Role {
    const ALL: [Self; 2] = [Self::CountingLines, Self::NamingCrates];

    /// The name this program stands in for the compiler under.
    const fn program(self) -> &'static str {
        match self {
            Self::CountingLines => "flui-counting-rustc",
            Self::NamingCrates => "flui-naming-rustc",
        }
    }

    /// The variable that names the wrapper the project configures itself, which the compiler is
    /// still started through.
    const fn through(self) -> &'static str {
        match self {
            Self::CountingLines => "FLUI_COUNTING_THROUGH",
            Self::NamingCrates => "FLUI_NAMING_THROUGH",
        }
    }

    /// The key of cargo's `[build]` table that names the program.
    const fn key(self) -> &'static str {
        match self {
            Self::CountingLines => "rustc-workspace-wrapper",
            Self::NamingCrates => "rustc-wrapper",
        }
    }

    /// The variables cargo takes the program from, the first one first.
    const fn variables(self) -> [&'static str; 2] {
        match self {
            Self::CountingLines => [
                "RUSTC_WORKSPACE_WRAPPER",
                "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
            ],
            Self::NamingCrates => ["RUSTC_WRAPPER", "CARGO_BUILD_RUSTC_WRAPPER"],
        }
    }
}

/// The variables a cargo that `flui` stands in for is given and hands on, which are of nobody else.
pub(crate) fn variables() -> [&'static str; 2] {
    Role::ALL.map(Role::through)
}

/// This program in the place of the compiler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StandIn {
    role: Role,
    link: String,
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
    pub(crate) fn try_new(role: Role, directory: &Path, beside: &Path) -> io::Result<Self> {
        let files = cargo_config::files(directory, cargo_config::cargo_home(directory));
        let through = configured(role, |name| std::env::var_os(name), directory, &files);
        let this = std::env::current_exe()?;
        let link = beside
            .join(identity(&this, through.as_deref())?)
            .join(format!(
                "{}{}",
                role.program(),
                std::env::consts::EXE_SUFFIX
            ));
        place(&this, &link)?;
        let link = link
            .to_str()
            .ok_or_else(|| io::Error::other(format!("{} is not Unicode", link.display())))?;
        Ok(Self {
            role,
            link: link.to_owned(),
            through,
        })
    }

    /// `cargo`, which starts the compiler through this program. What cargo starts beside the compiler, a
    /// test above all, is told nothing of it.
    pub(crate) fn compiles_for(&self, cargo: CargoCommand) -> CargoCommand {
        let link = toml::Value::from(self.link.as_str());
        let cargo = cargo
            .arg("--config")
            .arg(format!("build.{}={link}", self.role.key()))
            // It would go before the configuration.
            .without_env(self.role.variables()[0]);
        match &self.through {
            Some(wrapper) => cargo.env(self.role.through(), wrapper),
            None => cargo.without_env(self.role.through()),
        }
    }

    /// The variables that have a cargo start the compiler through this program, for one that starts
    /// nothing beside the compiler and build scripts, which cargo names the program to itself.
    pub(crate) fn variables(&self) -> impl Iterator<Item = (&'static str, OsString)> {
        let through = self.through.clone();
        let through = through.map(|wrapper| (self.role.through(), wrapper));
        std::iter::once((self.role.variables()[0], self.link.clone().into())).chain(through)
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
    Ok(short(hasher))
}

/// The first eight bytes of what `hasher` makes of its input, enough to tell a few names apart.
fn short(hasher: Sha256) -> String {
    let digest: [u8; 32] = hasher.finalize().into();
    let (short, _) = digest.split_first_chunk().unwrap_or((&[0; 8], &[]));
    format!("{:016x}", u64::from_be_bytes(*short))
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
    let made = made_in.path().join("flui");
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

/// The wrapper the project's cargo configuration names where `role` stands in, for a cargo
/// that runs in `directory`: that of the variables `var` tells, then of `files`, the nearest first.
/// An empty name is none.
fn configured(
    role: Role,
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
                let wrapper = build.get(role.key())?.as_str()?;
                // The directory that holds `.cargo`.
                let root = layer.file.ancestors().nth(2).unwrap_or(Path::new(""));
                Some(named_in(root, wrapper.into()))
            })
        })
    };
    role.variables()
        .into_iter()
        .find_map(var)
        .map(|wrapper| named_in(directory, wrapper))
        .or_else(from_files)
        .filter(|wrapper| !wrapper.is_empty())
}

/// Runs the compiler cargo named, where cargo started this program in its place; comes back where it
/// did not.
pub(crate) fn stand_in_for_the_compiler() {
    let mut arguments = std::env::args_os();
    let role = arguments.next().and_then(|name| {
        let name = Path::new(&name).file_stem()?.to_owned();
        Role::ALL.into_iter().find(|role| name == role.program())
    });
    let Some((role, program)) = role.zip(arguments.next()) else {
        return;
    };
    let mut command = match std::env::var_os(role.through()) {
        Some(wrapper) => {
            let mut command = Command::new(wrapper);
            command.arg(program);
            command
        }
        None => Command::new(program),
    };
    let mut arguments: Vec<OsString> = arguments.collect();
    // Cargo hands a build script the wrapper too: what the script compiles, for another system it
    // may be, is not the app. This variable is set for build scripts alone.
    let is_for_a_build_script = std::env::var_os("CARGO_CFG_TARGET_ARCH").is_some();
    let crate_kind = CrateKind::of(&arguments, Path::new(""));
    match role {
        _ if is_for_a_build_script => {}
        Role::CountingLines if crate_kind.is_of_the_app => {
            arguments.extend(["-C", "instrument-coverage"].map(OsString::from));
        }
        Role::NamingCrates if crate_kind.is_of_the_app && crate_kind.is_for_a_named_target => {
            let name = name_of_the_package(|variable| std::env::var_os(variable));
            if let Err(error) = name_the_crate(&mut arguments, &name, Path::new("")) {
                // The compiler answers for the file it cannot read either.
                crate::ui::debug(format!("the crate keeps cargo's name: {error}"));
            }
        }
        Role::CountingLines | Role::NamingCrates => {}
    }
    command.args(&arguments);
    run_in_place(command)
}

/// What a compiler is started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct CrateKind {
    /// It compiles a crate that runs with the app or its tests: a build script and a procedural macro
    /// run while cargo builds, and with no crate named the compiler is asked about itself.
    is_of_the_app: bool,
    /// Its target is named, as it is for no crate that runs while cargo builds: not for what a
    /// procedural macro or a build script depends on either.
    is_for_a_named_target: bool,
}

impl CrateKind {
    /// Of a compiler started in `directory` with `arguments`.
    fn of(arguments: &[OsString], directory: &Path) -> Self {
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
        // Cargo asks what the compiler's target is with a crate of the name `___`.
        let is_named = of("--crate-name")
            .next()
            .is_some_and(|name| name != "___" && !name.starts_with("build_script_"));
        Self {
            is_of_the_app: is_named && !of("--crate-type").any(|kind| kind == "proc-macro"),
            is_for_a_named_target: of("--target").next().is_some(),
        }
    }
}

/// What tells the package cargo compiles a crate of from every other, and one build of it from no
/// other: `variable` gives those cargo sets for the compiler. The compiler itself tells a library
/// from a program of one name.
fn name_of_the_package(variable: impl Fn(&str) -> Option<OsString>) -> String {
    let mut hasher = Sha256::new();
    for name in ["CARGO_PKG_NAME", "CARGO_PKG_VERSION", "CARGO_MANIFEST_DIR"] {
        let value = variable(name).unwrap_or_default();
        hasher.update(value.len().to_le_bytes());
        hasher.update(value.as_encoded_bytes());
    }
    short(hasher)
}

/// Puts `name` in the place of what cargo has the compiler tell the crate by, in `arguments` or in
/// the file one of them names in `directory`, which cargo wrote for this one compiler.
fn name_the_crate(arguments: &mut [OsString], name: &str, directory: &Path) -> io::Result<()> {
    let name = format!("{METADATA}{name}");
    for argument in arguments {
        let Some(given) = argument.to_str() else {
            continue;
        };
        if given.starts_with(METADATA) {
            *argument = name.clone().into();
        } else if let Some(lines) = argument_file(given, directory) {
            let lines: Vec<String> = lines?
                .into_iter()
                .map(|line| {
                    if line.starts_with(METADATA) {
                        name.clone()
                    } else {
                        line
                    }
                })
                .collect();
            let file = directory.join(given.trim_start_matches('@'));
            std::fs::write(file, lines.join("\n"))?;
        }
    }
    Ok(())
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
            let kind = CrateKind::of(&given, directory);
            assert_eq!(kind.is_of_the_app, expected, "{arguments}");
            assert!(!kind.is_for_a_named_target, "{arguments}");
            // As cargo gives them where they are too long for a command line.
            std::fs::write(directory.join("given"), arguments.replace(' ', "\n")).expect("a file");
            assert_eq!(CrateKind::of(&["@given".into()], directory), kind);
        }
        let given = ["--crate-name", "app", "--target", "wasm32-wasip1"].map(OsString::from);
        assert!(CrateKind::of(&given, directory).is_for_a_named_target);
    }

    /// The compiler takes what it tells a crate by from the package alone, wherever cargo gives it.
    #[test]
    fn a_crate_is_named_by_its_package() {
        let of = |package: &'static str, version: &'static str, root: &'static str| {
            name_of_the_package(move |variable| {
                let value = match variable {
                    "CARGO_PKG_NAME" => package,
                    "CARGO_PKG_VERSION" => version,
                    "CARGO_MANIFEST_DIR" => root,
                    _ => return None,
                };
                Some(value.into())
            })
        };
        let name = of("app", "0.1.0", "/app");
        assert_eq!(of("app", "0.1.0", "/app"), name);
        for other in [
            of("ap", "p0.1.0", "/app"),
            of("app", "0.2.0", "/app"),
            of("app", "0.1.0", "/other"),
        ] {
            assert_ne!(other, name);
        }

        let given = [
            "-C",
            "metadata=01",
            "-C",
            "extra-filename=-01",
            "src/lib.rs",
        ];
        let named = format!("metadata={name}");
        let expected = ["-C", &named, "-C", "extra-filename=-01", "src/lib.rs"];
        let mut arguments = given.map(OsString::from);
        name_the_crate(&mut arguments, &name, Path::new("")).expect("no file is read");
        assert_eq!(arguments, expected.map(OsString::from));

        let directory = tempfile::tempdir().expect("a scratch directory");
        let file = directory.path().join("given");
        std::fs::write(&file, given.join("\n")).expect("a file");
        let mut arguments = ["@given"].map(OsString::from);
        name_the_crate(&mut arguments, &name, directory.path()).expect("the file is there");
        assert_eq!(arguments, ["@given"].map(OsString::from));
        let written = std::fs::read_to_string(&file).expect("the file");
        assert_eq!(written.lines().collect::<Vec<_>>(), expected);
        let mut arguments = ["@none"].map(OsString::from);
        assert!(name_the_crate(&mut arguments, &name, directory.path()).is_err());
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
            configured(Role::CountingLines, var, Path::new("here"), files)
        };
        let [first, second] = Role::CountingLines.variables();

        assert_eq!(of(&unset, &files), Some(in_near.into_os_string()));
        assert_eq!(of(&unset, &[far.clone(), near]), Some("wrap".into()));
        assert_eq!(of(&unset, &[none, far]), None, "an empty name is none");
        assert_eq!(of(&set(second, "mine"), &files), Some("mine".into()));
        assert_eq!(of(&set(first, ""), &files), None);
        // Cargo reads a variable's path against its own directory, which is not the compiler's.
        let in_here = Path::new("here").join("./wrap").into_os_string();
        assert_eq!(of(&set(first, "./wrap"), &files), Some(in_here));
        let other = configured(Role::NamingCrates, unset, Path::new("here"), &files);
        assert_eq!(other, None, "each role has a key of its own");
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
