use std::path::{Path, PathBuf};

use crate::dependency_skills;
use crate::error::{CliError, CliResult};
use crate::runner::{CargoCommand, OutputStyle};
use crate::skills;
use crate::ui;
use console::style;
use serde_json::json;

/// What `flui analyze` checks.
#[derive(Debug)]
pub(crate) enum Scope {
    /// The project's agent skills, then clippy over the workspace.
    Project {
        /// Apply clippy's fixes.
        fix: bool,
        /// Add clippy's pedantic group.
        pedantic: bool,
    },
    /// The agent skills at these paths alone: a skill directory, a `SKILL.md`, or a directory
    /// that holds skills.
    Skills(Vec<PathBuf>),
}

/// Execute the analyze command.
///
/// # Errors
///
/// Returns `CliError::AnalysisFailed` if a skill breaks the format or clippy finds issues.
pub(crate) fn execute(scope: Scope) -> CliResult<()> {
    ui::intro(style(" flui analyze ").on_blue().black())?;

    let (fix, pedantic) = match scope {
        Scope::Skills(dirs) => return lint_skills_alone(&dirs),
        Scope::Project { fix, pedantic } => (fix, pedantic),
    };

    let root = workspace_root();
    let roots: Vec<PathBuf> = skills::PROJECT_SKILL_DIRS
        .iter()
        .map(|dir| root.join(dir))
        .collect();
    let dependencies_clean = report_dependency_skills(&root)?;
    let skills_clean = report_skills(&skills::lint_project(&roots))? && dependencies_clean;

    let mut cmd = CargoCommand::clippy()
        .workspace()
        .all_targets()
        .deny_warnings();

    if pedantic {
        cmd = cmd.pedantic();
        ui::info(format!("Pedantic mode: {}", style("enabled").cyan()))?;
    }

    if fix {
        cmd = cmd.fix();
        ui::info("Auto-fixing issues...")?;
        // `cargo clippy --fix` refuses to run on a dirty working tree (and we
        // never pass `--allow-dirty` silently — that would hide fixes from
        // review). Say so up front instead of letting cargo's own refusal be
        // the first the user hears of it.
        ui::note(
            "Before it runs",
            "cargo clippy --fix refuses a dirty working tree.\n\
             Commit or `git stash` first if the command below fails.",
        )?;
    }

    // Clippy's diagnostics go to stderr, but capture under `--json` anyway
    // for the same reason as `test`/`format`: stdout must stay pure NDJSON
    // regardless of what a given cargo subcommand happens to do today.
    let output_style = if ui::is_json() {
        OutputStyle::Captured
    } else {
        OutputStyle::Streaming
    };

    match cmd.output_style(output_style).run() {
        Ok(_) if !skills_clean => {
            ui::emit("analyze.done", &json!({ "ok": false }));
            ui::outro_cancel("Analysis found issues in the agent skills")?;
            Err(CliError::AnalysisFailed)
        }
        Ok(_) => {
            ui::emit("analyze.done", &json!({ "ok": true }));
            ui::outro(style("Analysis complete - no issues found").green())?;
            Ok(())
        }
        Err(err) => {
            ui::emit("analyze.done", &json!({ "ok": false }));
            ui::outro_cancel("Analysis found issues")?;
            Err(err)
        }
    }
}

/// `flui analyze --skills <PATH>…`: the skills under `roots`, and no clippy.
fn lint_skills_alone(roots: &[PathBuf]) -> CliResult<()> {
    if report_skills(&skills::lint_named(roots))? {
        ui::emit("analyze.done", &json!({ "ok": true }));
        ui::outro(style("Every agent skill is in the format").green())?;
        Ok(())
    } else {
        ui::emit("analyze.done", &json!({ "ok": false }));
        ui::outro_cancel("Analysis found issues in the agent skills")?;
        Err(CliError::AnalysisFailed)
    }
}

/// Prints how many skills `report` read and each of its findings; `true` when there is none.
pub(crate) fn report_skills(report: &skills::Report) -> CliResult<bool> {
    for finding in &report.findings {
        ui::emit(
            "analyze.skill",
            &json!({
                "path": finding.path.display().to_string(),
                "message": finding.message,
            }),
        );
        ui::error(finding)?;
    }
    if report.skills > 0 {
        let noun = if report.skills == 1 {
            "skill"
        } else {
            "skills"
        };
        ui::info(format!("Checked {} agent {noun}", report.skills))?;
    }
    Ok(report.findings.is_empty())
}

/// Prints each copy of a dependency's skill under `root` that is out of date or whose package
/// the application left, and how many shipped skills have no copy; `true` when no copy is out
/// of date. A workspace `cargo metadata` cannot read is a warning: clippy then says why.
fn report_dependency_skills(root: &Path) -> CliResult<bool> {
    let metadata = match dependency_skills::metadata(root) {
        Ok(metadata) => metadata,
        Err(error) => {
            ui::warning(format!(
                "The dependencies' skills were not checked: cargo metadata failed: {error}"
            ))?;
            return Ok(true);
        }
    };
    let (shipped, mut findings) = dependency_skills::shipped(&metadata);
    let check = dependency_skills::check(root, &shipped);
    findings.extend(check.findings);
    for finding in &findings {
        ui::emit(
            "analyze.skill",
            &json!({
                "path": finding.path.display().to_string(),
                "message": finding.message,
            }),
        );
        ui::error(finding)?;
    }
    for skill in &check.missing {
        ui::emit(
            "analyze.skill_not_copied",
            &json!({ "package": skill.package, "version": skill.version, "dir": skill.dir }),
        );
    }
    if !check.missing.is_empty() {
        let names: Vec<String> = check.missing.iter().map(ToString::to_string).collect();
        ui::info(format!(
            "Skills your FLUI dependencies ship are not in {}: {}. Run `flui skills sync` to \
             copy them",
            dependency_skills::SYNC_DIR,
            names.join(", ")
        ))?;
    }
    Ok(findings.is_empty())
}

/// The root of the workspace clippy checks from here, where the project's skill directories
/// are: `cargo locate-project --workspace` from a member's subdirectory too. The working
/// directory where cargo names none, and clippy then reports why.
pub(crate) fn workspace_root() -> PathBuf {
    std::process::Command::new("cargo")
        .args(["locate-project", "--workspace", "--message-format", "plain"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .and_then(|manifest| {
            std::path::Path::new(manifest.trim())
                .parent()
                .map(std::path::Path::to_path_buf)
        })
        .unwrap_or_else(|| PathBuf::from("."))
}
