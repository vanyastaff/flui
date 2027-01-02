//! Shared helpers for `flui-cli`'s integration tests (`cli_it`).
//!
//! Only helpers genuinely shared across multiple CLI test modules live here:
//! spawning the built `flui` binary, locating the workspace root, parsing
//! strict NDJSON `--json` output, and writing fixture files.

use std::fs;
use std::path::{Path, PathBuf};

/// An [`assert_cmd::Command`] for the built `flui` binary.
pub(crate) fn flui() -> assert_cmd::Command {
    assert_cmd::cargo::cargo_bin_cmd!("flui")
}

/// A [`std::process::Command`] for the built `flui` binary (for `.spawn()` or
/// custom piped stdio).
pub(crate) fn flui_process() -> std::process::Command {
    std::process::Command::new(env!("CARGO_BIN_EXE_flui"))
}

/// The workspace root (`<root>/crates/flui-cli` -> `<root>`).
pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(2)
        .expect("crates/flui-cli sits two levels below the workspace root")
        .to_path_buf()
}

/// Parse strict NDJSON stdout from a `--json` invocation into JSON values.
///
/// Blank lines are rejected so a regression that emits stray whitespace on
/// stdout fails immediately.
pub(crate) fn ndjson_events(stdout: &[u8]) -> Vec<serde_json::Value> {
    let text = std::str::from_utf8(stdout).expect("flui --json stdout must be UTF-8");
    text.lines()
        .map(|line| {
            serde_json::from_str::<serde_json::Value>(line).unwrap_or_else(|err| {
                panic!("invalid NDJSON line {line:?}: {err}\nfull stdout:\n{text}")
            })
        })
        .collect()
}

/// Create parent directories as needed and write `contents` to `path`.
pub(crate) fn write_file(path: impl AsRef<Path>, contents: impl AsRef<[u8]>) {
    let path = path.as_ref();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .unwrap_or_else(|err| panic!("create parent dir {}: {err}", parent.display()));
    }
    fs::write(path, contents)
        .unwrap_or_else(|err| panic!("write fixture {}: {err}", path.display()));
}
