//! The rustflags a `flui` command adds to the author's, and what a release
//! build gives cargo.
//!
//! rustc writes the path of every source file a panic can name (each
//! `core::panic::Location`) into the binary, and a path outside the package
//! being compiled is absolute: the cargo registry under `CARGO_HOME`, a path
//! dependency, the target directory's generated files. Shipped, those name the
//! build machine's user and folders. A release build of `flui build` sets
//! cargo's [`trim-paths`] to `"object"`, which rewrites them in the binary and
//! leaves the paths a compiler message names as they are. A debug build keeps
//! the full paths, which debuggers and editors open.
//!
//! Added flags join the rustflags the author already gives cargo, from whichever
//! one source cargo reads them (its order: `CARGO_ENCODED_RUSTFLAGS`, then
//! `RUSTFLAGS`, then every `target.<triple>` and matching `target.<cfg>`
//! table's `rustflags`, then `build.rustflags`), so a build keeps its linker
//! and CPU flags. A configuration file that gives them as a string, which
//! cargo refuses to merge with a `--config` array, is read here and its flags
//! passed whole in `CARGO_ENCODED_RUSTFLAGS`.
//!
//! [`trim-paths`]: https://doc.rust-lang.org/cargo/reference/profiles.html#trim-paths

use std::path::Path;
use std::str::FromStr as _;

use cargo_platform::{Cfg, Platform};

use crate::build::error::BuildResult;
use crate::build::toolchain::{cargo_config, environment};

/// The separator cargo puts between the flags of `CARGO_ENCODED_RUSTFLAGS`.
const ENCODED_SEPARATOR: char = '\x1f';

/// The cargo configuration under which a release binary names no directory of
/// the build machine. It wins over the project's manifest.
const TRIM_PATHS: &str = "profile.release.trim-paths=\"object\"";

/// What a release build of the project in `dir` for `triple` gives cargo on
/// top of its own arguments: [`TRIM_PATHS`], and the flags `more` joined to the
/// rustflags this process's environment and the project's cargo configuration
/// give.
///
/// # Errors
///
/// When `more` holds a flag and `rustc` cannot list the target's cfgs that a
/// `target.'cfg(…)'` table needs.
pub(crate) fn release_rustflags(
    dir: &Path,
    triple: &str,
    more: &[String],
) -> BuildResult<CargoRustflags> {
    let mut given = if more.is_empty() {
        CargoRustflags::default()
    } else {
        rustflags_source(dir, triple)?.joined(more)
    };
    given
        .args
        .extend(["--config".to_owned(), TRIM_PATHS.to_owned()]);
    Ok(given)
}

/// The source a build for `triple` run in `dir` reads its rustflags from: this process's
/// environment, then the cargo configuration `dir` sees.
///
/// # Errors
///
/// When `rustc` cannot list the target's cfgs that a `target.'cfg(…)'` table needs.
pub(crate) fn rustflags_source(dir: &Path, triple: &str) -> BuildResult<RustflagsSource> {
    let configs = cargo_config::tables_by_precedence(dir, cargo_config::cargo_home(dir));
    RustflagsSource::of_build(
        triple,
        |name| std::env::var(name).ok(),
        &configs,
        || environment::target_cfg(dir, triple),
    )
}

/// The source cargo reads a build's rustflags from, of the four it tries in
/// turn (the module documentation lists them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RustflagsSource {
    /// `CARGO_ENCODED_RUSTFLAGS`, as given.
    Encoded(String),
    /// `RUSTFLAGS`, as given.
    Plain(String),
    /// A `target.<triple>` or matching `target.<cfg>` table, in a file or
    /// `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`, each file's value an array: the
    /// build's triple.
    Target(String),
    /// `build.rustflags` or `CARGO_BUILD_RUSTFLAGS`, each file's value an
    /// array, or none at all.
    Build,
    /// A configuration whose source gives the flags as a string in a file,
    /// which cargo refuses to merge with a `--config` array: the flags it
    /// gives, in cargo's order.
    Configured(Vec<String>),
}

impl RustflagsSource {
    /// The source of a build for `triple` with the variables `var` answers,
    /// the cargo configuration files `configs` (each parsed, nearest first),
    /// and the cfgs of the target, asked of `target_cfg` only when a file has
    /// a `target.'cfg(…)'.rustflags` table.
    ///
    /// # Errors
    ///
    /// What `target_cfg` answers.
    pub(crate) fn of_build(
        triple: &str,
        var: impl Fn(&str) -> Option<String>,
        configs: &[toml::Table],
        target_cfg: impl FnOnce() -> BuildResult<Vec<Cfg>>,
    ) -> BuildResult<Self> {
        if let Some(flags) = var("CARGO_ENCODED_RUSTFLAGS") {
            return Ok(Self::Encoded(flags));
        }
        if let Some(flags) = var("RUSTFLAGS") {
            return Ok(Self::Plain(flags));
        }
        let target_tables = || {
            configs
                .iter()
                .filter_map(|config| config.get("target")?.as_table())
                .flat_map(|targets| targets.iter())
                .filter(|(_, table)| table.get("rustflags").is_some())
                .map(|(key, _)| key.as_str())
        };
        let mut keys: Vec<&str> = target_tables()
            .filter(|key| *key == triple)
            .take(1)
            .collect();
        let cfg_keys: Vec<&str> = target_tables()
            .filter(|key| key.starts_with("cfg("))
            .collect();
        if !cfg_keys.is_empty() {
            let cfgs = target_cfg()?;
            for key in cfg_keys {
                let matches =
                    Platform::from_str(key).is_ok_and(|platform| platform.matches(triple, &cfgs));
                if matches && !keys.contains(&key) {
                    keys.push(key);
                }
            }
        }
        let target_variable = format!(
            "CARGO_TARGET_{}_RUSTFLAGS",
            triple.to_ascii_uppercase().replace(['-', '.'], "_")
        );
        let target_variable = var(&target_variable);
        // Each key's values, nearest file first.
        let (per_key, variable, source): (Vec<Vec<&toml::Value>>, Option<String>, Self) =
            if target_variable.is_some() || !keys.is_empty() {
                let per_key = keys
                    .iter()
                    .map(|key| {
                        configs
                            .iter()
                            .filter_map(|config| config.get("target")?.get(*key)?.get("rustflags"))
                            .collect()
                    })
                    .collect();
                (per_key, target_variable, Self::Target(triple.to_owned()))
            } else {
                let values = configs
                    .iter()
                    .filter_map(|config| config.get("build")?.get("rustflags"))
                    .collect();
                (vec![values], var("CARGO_BUILD_RUSTFLAGS"), Self::Build)
            };
        if !per_key.iter().flatten().any(|value| value.is_str()) {
            return Ok(source);
        }
        let mut flags: Vec<String> = per_key
            .iter()
            .flat_map(|values| key_flags(values))
            .collect();
        flags.extend(
            variable
                .iter()
                .flat_map(|value| value.split_whitespace().map(str::to_owned)),
        );
        Ok(Self::Configured(flags))
    }

    /// What cargo is given so that `flags` follow the author's rustflags from this source:
    /// nothing when there are none to add.
    pub(crate) fn joined(&self, flags: &[String]) -> CargoRustflags {
        if flags.is_empty() {
            return CargoRustflags::default();
        }
        let encoded = |author: Vec<String>| {
            let all: Vec<String> = author.into_iter().chain(flags.iter().cloned()).collect();
            CargoRustflags {
                args: Vec::new(),
                env: vec![(
                    "CARGO_ENCODED_RUSTFLAGS",
                    all.join(&ENCODED_SEPARATOR.to_string()),
                )],
            }
        };
        match self {
            Self::Encoded(author) => encoded(
                author
                    .split(ENCODED_SEPARATOR)
                    .filter(|flag| !flag.is_empty())
                    .map(str::to_owned)
                    .collect(),
            ),
            // `CARGO_ENCODED_RUSTFLAGS` comes before `RUSTFLAGS`, which cargo
            // splits at whitespace: the same flags, then these, whose paths
            // may hold a space.
            Self::Plain(author) => encoded(author.split_whitespace().map(str::to_owned).collect()),
            // A `--config` array joins the arrays of the same key from every
            // configuration file and variable.
            Self::Target(triple) => {
                CargoRustflags::config(&format!("target.{}.rustflags", toml_key(triple)), flags)
            }
            Self::Build => CargoRustflags::config("build.rustflags", flags),
            // `CARGO_ENCODED_RUSTFLAGS` comes before every configuration, so
            // it carries the configured flags themselves.
            Self::Configured(author) => encoded(author.clone()),
        }
    }
}

/// The flags cargo reads from one key's values, nearest file first: the
/// nearest string, split at whitespace, where one gives a string (a nearer
/// string replaces a farther one, and cargo refuses a string and an array
/// together), else every array, farthest first.
fn key_flags(values: &[&toml::Value]) -> Vec<String> {
    if let Some(flags) = values.iter().find_map(|value| value.as_str()) {
        return flags.split_whitespace().map(str::to_owned).collect();
    }
    values
        .iter()
        .rev()
        .filter_map(|value| value.as_array())
        .flatten()
        .filter_map(toml::Value::as_str)
        .map(str::to_owned)
        .collect()
}

/// The arguments and variables a cargo command takes on top of its own so
/// that rustc gets the author's flags and the added ones.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct CargoRustflags {
    /// Cargo arguments (`--config <key>=<value>`).
    pub(crate) args: Vec<String>,
    /// Variables to set on the command.
    pub(crate) env: Vec<(&'static str, String)>,
}

impl CargoRustflags {
    fn config(key: &str, flags: &[String]) -> Self {
        let array = toml::Value::Array(flags.iter().cloned().map(toml::Value::String).collect());
        Self {
            args: vec!["--config".into(), format!("{key}={array}")],
            env: Vec::new(),
        }
    }
}

/// A target triple as a TOML key: quoted, since a triple such as
/// `thumbv7em-none-eabihf` is bare-safe but one with a `.` (a custom target's
/// file name) is not.
fn toml_key(triple: &str) -> String {
    toml::Value::String(triple.to_owned()).to_string()
}

#[cfg(test)]
mod tests;
