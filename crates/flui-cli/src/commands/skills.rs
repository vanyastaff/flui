//! `flui skills sync`: the skills the application's FLUI dependencies ship, copied into
//! `.agents/skills` ([`crate::dependency_skills`]) and checked by the skill lint.

use console::style;
use serde_json::json;

use crate::commands::analyze::{report_skills, workspace_root};
use crate::dependency_skills::{self, SYNC_DIR};
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::skills;
use crate::ui;

/// Copies the shipped skills, removes the copies of skills no dependency ships any more, and
/// lints what was copied.
///
/// # Errors
///
/// `cargo metadata` failed, a skill could not be read, copied or removed, or a copy breaks the
/// Agent Skills format.
pub(crate) fn sync() -> CliResult<()> {
    ui::intro(style(" flui skills sync ").on_blue().black())?;
    let root = workspace_root();
    let metadata = dependency_skills::metadata(&root)
        .context("cargo metadata could not read the application's dependencies")?;
    let (shipped, mut refused) = dependency_skills::shipped(&metadata);
    let done = dependency_skills::sync(&root, &shipped);
    for skill in &done.copied {
        ui::emit(
            "skills.copied",
            &json!({
                "package": skill.package,
                "version": skill.version,
                "path": root.join(SYNC_DIR).join(&skill.dir).display().to_string(),
            }),
        );
        ui::success(format!(
            "Copied {} {} into {SYNC_DIR}/{}",
            skill.package, skill.version, skill.dir
        ))?;
    }
    for dir in &done.removed {
        ui::emit(
            "skills.removed",
            &json!({ "path": dir.display().to_string() }),
        );
        ui::info(format!("Removed {}", dir.display()))?;
    }
    refused.extend(done.refused);
    for finding in &refused {
        ui::emit(
            "skills.refused",
            &json!({
                "path": finding.path.display().to_string(),
                "message": finding.message,
            }),
        );
        ui::error(finding)?;
    }
    if done.unchanged > 0 {
        ui::info(format!("{} copies already current", done.unchanged))?;
    }
    let copies: Vec<_> = shipped
        .iter()
        .map(|skill| root.join(SYNC_DIR).join(&skill.dir))
        .filter(|dir| dir.join(dependency_skills::MARKER).is_file())
        .collect();
    let lint_clean = copies.is_empty() || report_skills(&skills::lint_named(&copies))?;
    let ok = refused.is_empty() && lint_clean;
    ui::emit("skills.done", &json!({ "ok": ok }));
    if ok {
        ui::outro(style("The dependencies' skills are current").green())?;
        Ok(())
    } else {
        ui::outro_cancel("Some dependency skills were not copied or break the format")?;
        Err(CliError::AnalysisFailed)
    }
}
