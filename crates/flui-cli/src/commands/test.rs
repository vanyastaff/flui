use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::CliResult;
use crate::runner::{CargoCommand, OutputStyle};
use crate::ui;
use console::style;
use serde_json::json;

/// The variable that names the root a scenario tester writes the capture of a failed step under
/// (ADR-0406 §2).
const CAPTURE_ROOT: &str = "FLUI_TEST_CAPTURE";

/// The variable that makes a scenario tester write the capture of every step that returns too.
const CAPTURE_EVERY: &str = "FLUI_TEST_CAPTURE_EVERY";

/// Options of `flui test`.
#[derive(Debug, Clone, Default)]
pub(crate) struct TestOptions {
    /// Optional test name filter.
    pub(crate) filter: Option<String>,
    /// Run only unit tests (`--lib`).
    pub(crate) unit: bool,
    /// Run only integration tests (`--tests`).
    pub(crate) integration: bool,
    /// Build the tests in release mode.
    pub(crate) release: bool,
    /// Write the capture of every step that returns, not only of a failed one.
    pub(crate) capture: bool,
    /// Arguments forwarded to the test harness after `--`.
    pub(crate) harness_args: Vec<String>,
}

/// Execute the test command.
///
/// # Errors
///
/// Returns `CliError::TestsFailed` if any tests fail.
pub(crate) fn execute(options: TestOptions) -> CliResult<()> {
    let TestOptions {
        filter,
        unit,
        integration,
        release,
        capture,
        harness_args,
    } = options;
    ui::intro(style(" flui test ").on_yellow().black())?;

    let mut cmd = CargoCommand::test();
    // A root the caller set wins; otherwise the root is the project's, named for its commit.
    let root = match std::env::var_os(CAPTURE_ROOT) {
        Some(root) => Some(PathBuf::from(root)),
        None => match crate::build::util::cargo::target_directory(Path::new(".")) {
            Ok(target) => {
                let root = capture_root(&target, revision(Path::new(".")).as_ref());
                cmd = cmd.env(CAPTURE_ROOT, OsString::from(&root));
                Some(root)
            }
            Err(error) => {
                ui::warning(format!("Captures are off: {error}"))?;
                None
            }
        },
    };
    if capture {
        cmd = cmd.env(CAPTURE_EVERY, "1");
    }
    ui::emit(
        "test.start",
        &json!({ "captures": root, "every_step": capture }),
    );
    if let Some(root) = &root {
        ui::info(format!("Captures: {}", style(root.display()).cyan()))?;
    }

    if release {
        cmd = cmd.release();
    }
    cmd = cmd.separator_args(harness_args);

    if let Some(ref f) = filter {
        cmd = cmd.filter(f);
        ui::info(format!("Filter: {}", style(f).cyan()))?;
    }

    if unit {
        cmd = cmd.lib_only();
        ui::info("Running unit tests only")?;
    } else if integration {
        cmd = cmd.integration_only();
        ui::info("Running integration tests only")?;
    }

    // Streaming inherits the child's stdout directly — fine in human mode,
    // but under `--json` our stdout must stay pure NDJSON, and `cargo
    // test`'s own harness prints "running N tests" / "test result: ok"
    // straight to stdout. Capture (and drop) it instead; the `test.done`
    // event already carries everything a machine consumer needs.
    let output_style = if ui::is_json() {
        OutputStyle::Captured
    } else {
        OutputStyle::Streaming
    };

    match cmd.output_style(output_style).run() {
        Ok(_) => {
            ui::emit("test.done", &json!({ "ok": true }));
            ui::outro(style("All tests passed").green())?;
            Ok(())
        }
        Err(err) => {
            ui::emit(
                "test.done",
                &json!({ "ok": false, "exit_code": err.exit_code() }),
            );
            ui::outro_cancel("Tests failed")?;
            Err(err)
        }
    }
}

/// The commit a project's tree is at, and whether the tree differs from it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Revision {
    /// The commit's abbreviated hash.
    commit: String,
    /// The tracked files differ from the commit.
    dirty: bool,
}

/// The revision of the git work tree that holds `dir`, or `None` outside one or without git.
fn revision(dir: &Path) -> Option<Revision> {
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_owned())
    };
    let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
    let dirty = !git(&["status", "--porcelain", "--untracked-files=no"])?.is_empty();
    Some(Revision { commit, dirty })
}

/// The root `flui test` names in [`CAPTURE_ROOT`]: one directory under the target directory per
/// revision, so the runs of two commits are two roots that `diff -r` sets side by side, and a
/// second run of one commit replaces the first test by test (ADR-0406 §2). A tree that is no git
/// work tree has one root, `worktree`.
fn capture_root(target: &Path, revision: Option<&Revision>) -> PathBuf {
    let name = revision.map_or_else(
        || "worktree".to_owned(),
        |revision| {
            if revision.dirty {
                format!("{}-dirty", revision.commit)
            } else {
                revision.commit.clone()
            }
        },
    );
    target.join("flui-captures").join(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_revision_has_its_own_root() {
        let target = Path::new("target");
        let clean = Revision {
            commit: "0123456789ab".to_owned(),
            dirty: false,
        };
        let dirty = Revision {
            dirty: true,
            ..clean.clone()
        };
        for (revision, expected) in [
            (Some(&clean), "target/flui-captures/0123456789ab"),
            (Some(&dirty), "target/flui-captures/0123456789ab-dirty"),
            (None, "target/flui-captures/worktree"),
        ] {
            assert_eq!(capture_root(target, revision), Path::new(expected));
        }
    }

    #[test]
    fn a_directory_outside_a_work_tree_has_no_revision() {
        let outside = tempfile::tempdir().expect("a scratch directory");
        assert_eq!(revision(outside.path()), None);
    }
}
