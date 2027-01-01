//! The program the project's cargo configuration starts the test programs of this machine
//! through, such as one that signs them or gives them a display.
//!
//! `flui` names itself their runner to learn what cargo starts, which takes the place of the
//! configured one, so the configured one is read here and each test's process starts through it.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use cargo_platform::{Cfg, Platform};

use crate::build::error::BuildResult;
use crate::build::toolchain::cargo_config;
use crate::build::toolchain::environment::target_cfg;

/// The variable that names the runner of `triple`'s programs, before every file.
pub(super) fn variable(triple: &str) -> String {
    let triple = triple.to_uppercase().replace(['-', '.'], "_");
    format!("CARGO_TARGET_{triple}_RUNNER")
}

/// The runner of the programs of this machine, `host`, for a cargo command run in `dir`, with its
/// arguments; nothing where none is configured.
pub(super) fn configured(dir: &Path, host: &str) -> BuildResult<Vec<OsString>> {
    if let Some(runner) = std::env::var_os(variable(host)) {
        // As cargo reads a runner in one text: words between spaces.
        let runner = runner.to_string_lossy();
        return Ok(resolved(runner.split_whitespace(), dir));
    }
    let files = cargo_config::files(dir, cargo_config::cargo_home(dir));
    in_files(&files, host, || target_cfg(dir, host))
}

/// The runner of `host` in `files`, the nearest first: a table named for the triple is before one
/// whose `cfg(…)` the triple meets, wherever each stands.
fn in_files(
    files: &[PathBuf],
    host: &str,
    cfg_of_host: impl FnOnce() -> BuildResult<Vec<Cfg>>,
) -> BuildResult<Vec<OsString>> {
    let mut named = Vec::new();
    for file in files {
        // A file's own table is its last layer, and is before what it includes.
        for layer in cargo_config::layers(file).iter().rev() {
            let targets = layer.table.get("target").and_then(toml::Value::as_table);
            for (name, target) in targets.into_iter().flatten() {
                let words: Vec<String> = match target.get("runner") {
                    Some(toml::Value::String(text)) => {
                        text.split_whitespace().map(str::to_owned).collect()
                    }
                    Some(toml::Value::Array(words)) => words
                        .iter()
                        .filter_map(|word| word.as_str().map(str::to_owned))
                        .collect(),
                    _ => continue,
                };
                // Cargo reads a relative path against the directory two above the file it is written
                // in: the one that holds `.cargo`.
                let root = layer.file.ancestors().nth(2).unwrap_or(Path::new(""));
                let runner = resolved(words.iter().map(String::as_str), root);
                if name == host {
                    return Ok(runner);
                }
                if let Ok(platform) = name.parse::<Platform>()
                    && matches!(platform, Platform::Cfg(_))
                {
                    named.push((platform, runner));
                }
            }
        }
    }
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let cfg = cfg_of_host()?;
    Ok(named
        .into_iter()
        .find(|(platform, _)| platform.matches(host, &cfg))
        .map_or_else(Vec::new, |(_, runner)| runner))
}

/// `words` with the program among them, the first, resolved as cargo resolves it: one that is a path
/// against `root`, a bare name on `PATH` when it is started.
fn resolved<'a>(words: impl Iterator<Item = &'a str>, root: &Path) -> Vec<OsString> {
    words
        .enumerate()
        .map(|(at, word)| {
            if at == 0 && word.contains(std::path::is_separator) {
                root.join(word).into_os_string()
            } else {
                OsString::from(word)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{in_files, variable};

    /// The runner is the one cargo would take: a triple's own before a `cfg`, the nearest file's
    /// before a farther one's, in either form it is written in.
    #[test]
    fn the_configured_runner_is_the_one_cargo_takes() {
        const HOST: &str = "x86_64-unknown-linux-gnu";
        const TRIPLE: &str = "[target.x86_64-unknown-linux-gnu]\n";
        const UNIX: &str = "[target.'cfg(unix)']\n";
        const OTHER: &str = "[target.'cfg(windows)']\n";

        let near = |table: &str| format!("{table}runner = \"near --flag\"\n");
        let far = |table: &str| format!("{table}runner = \"far\"\n");
        let words = |table: &str| format!("{table}runner = [\"far\", \"a b\"]\n");
        for (near, far, expected) in [
            (near(TRIPLE), far(TRIPLE), &["near", "--flag"][..]),
            (near(UNIX), words(TRIPLE), &["far", "a b"]),
            (near(UNIX), far(UNIX), &["near", "--flag"]),
            (near(OTHER), words(UNIX), &["far", "a b"]),
            (near(OTHER), String::new(), &[]),
        ] {
            let root = tempfile::tempdir().expect("a scratch directory");
            let files = [("near", &near), ("far", &far)].map(|(place, content)| {
                let file = root.path().join(place).join(".cargo").join("config.toml");
                std::fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
                std::fs::write(&file, content).expect("a configuration");
                file
            });
            let unix = || Ok(vec!["unix".parse().expect("a cfg")]);
            let runner = in_files(&files, HOST, unix).expect("a runner or none");
            assert_eq!(runner, expected, "{near}{far}");
        }
    }

    /// A runner written as a path is found from the directory that holds `.cargo`, and one in an
    /// included file from the directory above that file's, as cargo finds it.
    #[test]
    fn a_runner_written_as_a_path_is_beside_its_configuration() {
        let root = tempfile::tempdir().expect("a scratch directory");
        let write = |path: &str, content: &str| {
            let file = root.path().join(path);
            std::fs::create_dir_all(file.parent().expect("a directory")).expect("a directory");
            std::fs::write(&file, content).expect("a file");
            file
        };
        let own = "[target.host]\nrunner = \"tools/sign x/y\"\n";
        let including = "include = [\"extra/runner.toml\"]\n";
        write("including/.cargo/extra/runner.toml", own);
        for (file, content, beside) in [
            ("plain/.cargo/config.toml", own, "plain"),
            (
                "including/.cargo/config.toml",
                including,
                "including/.cargo",
            ),
        ] {
            let files = [write(file, content)];
            let runner = in_files(&files, "host", || Ok(Vec::new())).expect("a runner");
            let program = root.path().join(beside).join("tools/sign").into_os_string();
            assert_eq!(runner, [program, "x/y".into()], "{file}");
        }
    }

    #[test]
    fn the_variable_is_named_as_cargo_names_it() {
        assert_eq!(
            variable("aarch64-apple-darwin"),
            "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER"
        );
    }
}
