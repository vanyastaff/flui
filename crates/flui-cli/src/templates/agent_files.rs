//! The files a generated project gives an AI coding agent: `AGENTS.md`, the guide most agents
//! read first (Claude Code reads it through the one-line `CLAUDE.md`); the skills under
//! `.agents/skills/`, the location the Agent Skills format shares between agents; and, for an
//! application, `.mcp.json`, which registers `flui mcp` so the agent drives the running
//! application with no setup.
//!
//! The skills are the files under `src/templates/skills/`, compiled in, so the CLI's skill
//! lint reads the same text every project receives.

use std::fmt::Write as _;

use super::ProjectPlan;

/// One skill: its directory name and its `SKILL.md`.
struct Skill {
    name: &'static str,
    text: &'static str,
}

const VIEWS: Skill = Skill {
    name: "flui-views",
    text: include_str!("skills/flui-views/SKILL.md"),
};

const TESTS: Skill = Skill {
    name: "flui-tests",
    text: include_str!("skills/flui-tests/SKILL.md"),
};

const DRIVE: Skill = Skill {
    name: "flui-drive",
    text: include_str!("skills/flui-drive/SKILL.md"),
};

/// Claude Code's project file: it imports the shared guide rather than repeating it.
const CLAUDE_MD: &str = "@AGENTS.md\n";

/// `.mcp.json`: the `flui` MCP server, which connects to the application `flui run --agent`
/// started in this project. `control` adds the reload, the process and the animation clock to the
/// core tools.
const MCP_JSON: &str = r#"{
  "mcpServers": {
    "flui": {
      "command": "flui",
      "args": ["mcp", "--caps", "control,layout"]
    }
  }
}
"#;

/// Adds the agent files to `plan`: the guide and skills for every template, and the MCP
/// registration and the driving skill for an application, which is the only kind that runs.
pub(super) fn add(plan: ProjectPlan, name: &str, is_library: bool) -> ProjectPlan {
    let skills: &[Skill] = if is_library {
        &[VIEWS, TESTS]
    } else {
        &[VIEWS, TESTS, DRIVE]
    };
    let mut plan = plan
        .file("AGENTS.md", guide(name, is_library, skills))
        .file("CLAUDE.md", CLAUDE_MD);
    if !is_library {
        plan = plan.file(".mcp.json", MCP_JSON);
    }
    for skill in skills {
        plan = plan.file(
            format!(".agents/skills/{}/SKILL.md", skill.name),
            skill.text,
        );
    }
    plan
}

/// `AGENTS.md`: what the project is, the commands, the skills and the rules an agent follows.
fn guide(name: &str, is_library: bool, skills: &[Skill]) -> String {
    let kind = if is_library {
        "a library of FLUI views"
    } else {
        "a FLUI application"
    };
    let run = if is_library {
        ""
    } else {
        "- `flui run --agent`: run the application on this machine and serve it to an agent\n  \
         (the `flui` MCP server in `.mcp.json`); it rebuilds on each save.\n"
    };
    let mut skill_list = String::new();
    for skill in skills {
        writeln!(
            skill_list,
            "- [`{0}`](.agents/skills/{0}/SKILL.md): {1}",
            skill.name,
            summary(skill.text)
        )
        .expect("BUG: writing to a String cannot fail");
    }
    format!(
        "# {name}\n\
         \n\
         {name} is {kind}. FLUI is a declarative UI framework for Rust: a view is a struct\n\
         with a `build` method, as a Flutter widget is.\n\
         \n\
         ## Commands\n\
         \n\
         {run}\
         - `flui test`: run the tests.\n\
         - `flui analyze`: check the agent skills below, then run clippy.\n\
         - `flui skills sync`: copy the skills the FLUI dependencies ship into `.agents/skills`.\n\
         - `cargo fmt`: format the code before a commit.\n\
         \n\
         ## Skills\n\
         \n\
         Read the skill that fits the task before starting it.\n\
         \n\
         {skill_list}\
         \n\
         ## Rules\n\
         \n\
         - A change to what a user sees comes with a scenario that fails without it.\n\
         - Signals and handles are created in `#[state(..)]`; the body reads them and never\n  \
         writes them.\n\
         - Every control a user acts on has a name a test can find: its text or\n  \
         `Semantics::label`.\n\
         - No bare `unwrap()`: `expect(\"BUG: <invariant>\")` or a typed error.\n\
         - `flui test` and `flui analyze` pass before a change is done.\n"
    )
}

/// The first sentence of a skill's `description`, which says what it does.
fn summary(skill: &str) -> &str {
    let description = skill
        .lines()
        .find_map(|line| line.strip_prefix("description: "))
        .expect("BUG: a bundled skill has a one-line description");
    description
        .split_once(". ")
        .map_or(description, |(first, _)| first)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The skills the CLI bundles, as the lint reads them from the source tree.
    #[test]
    fn the_bundled_skills_pass_the_lint() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/templates/skills");
        let findings = crate::skills::lint_named(std::slice::from_ref(&dir)).findings;
        assert!(findings.is_empty(), "{findings:#?}");
        for skill in [VIEWS, TESTS, DRIVE] {
            assert!(
                dir.join(skill.name).join("SKILL.md").is_file(),
                "{}",
                skill.name
            );
        }
    }

    /// A generated project's skills pass the lint where an agent reads them, and its guide
    /// links each one.
    #[test]
    fn a_generated_project_carries_its_guide_and_skills() {
        for (is_library, expected) in [
            (false, &["flui-views", "flui-tests", "flui-drive"][..]),
            (true, &["flui-views", "flui-tests"][..]),
        ] {
            let plan = add(ProjectPlan::new(), "demo", is_library);
            let root = tempfile::tempdir().expect("a temporary directory");
            plan.write(root.path()).expect("the plan is written");
            let report = crate::skills::lint_named(&[root.path().join(".agents/skills")]);
            assert_eq!(report.skills, expected.len());
            let findings = report.findings;
            assert!(findings.is_empty(), "{findings:#?}");
            let guide = std::fs::read_to_string(root.path().join("AGENTS.md")).expect("a guide");
            for skill in expected {
                assert!(
                    guide.contains(&format!("(.agents/skills/{skill}/SKILL.md)")),
                    "the guide does not link {skill}:\n{guide}"
                );
                assert!(root.path().join(".agents/skills").join(skill).is_dir());
            }
            assert_eq!(
                std::fs::read_dir(root.path().join(".agents/skills"))
                    .expect("the skills directory")
                    .count(),
                expected.len()
            );
            assert_eq!(
                std::fs::read_to_string(root.path().join("CLAUDE.md")).expect("CLAUDE.md"),
                "@AGENTS.md\n"
            );
            match std::fs::read_to_string(root.path().join(".mcp.json")) {
                Ok(written) => {
                    assert!(!is_library, "a library registers no MCP server");
                    let config: serde_json::Value =
                        serde_json::from_str(&written).expect("valid JSON");
                    assert_eq!(
                        config["mcpServers"]["flui"]["args"],
                        serde_json::json!(["mcp", "--caps", "control,layout"])
                    );
                }
                Err(_) => assert!(is_library, "an application registers its MCP server"),
            }
            for skill in expected {
                let line = guide
                    .lines()
                    .find(|line| line.contains(&format!("[`{skill}`]")))
                    .expect("the skill's line");
                let summary = line
                    .split_once("): ")
                    .map(|(_, summary)| summary)
                    .expect("a summary");
                assert!(
                    summary.starts_with(char::is_uppercase)
                        && !summary.contains(". ")
                        && !summary.contains('\n')
                        && summary.len() > 20,
                    "{line}"
                );
            }
            assert_eq!(guide.contains("flui run --agent"), !is_library);
            let kind = if is_library {
                "demo is a library of FLUI views. FLUI is"
            } else {
                "demo is a FLUI application. FLUI is"
            };
            assert!(guide.contains(kind), "{guide}");
            assert_eq!(
                guide.contains("## Commands\n\n- `flui test`"),
                is_library,
                "a library has no run line:\n{guide}"
            );
        }
    }

    #[test]
    fn the_mcp_registration_runs_flui_mcp() {
        let config: serde_json::Value = serde_json::from_str(MCP_JSON).expect("valid JSON");
        assert_eq!(config["mcpServers"]["flui"]["command"], "flui");
        assert_eq!(
            config["mcpServers"]["flui"]["args"],
            serde_json::json!(["mcp", "--caps", "control,layout"])
        );
    }
}
