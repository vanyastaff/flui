use std::path::PathBuf;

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
    /// The agent skills under these directories alone.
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

    let roots: Vec<PathBuf> = skills::PROJECT_SKILL_DIRS
        .iter()
        .map(PathBuf::from)
        .collect();
    let skills_clean = report_skills(&skills::lint_project(&roots))?;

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
fn report_skills(report: &skills::Report) -> CliResult<bool> {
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
        ui::info(format!("Checked {} agent skills", report.skills))?;
    }
    Ok(report.findings.is_empty())
}
