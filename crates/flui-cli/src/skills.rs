//! The agent-skill lint: every `SKILL.md` under a directory checked against the Agent Skills
//! format (<https://agentskills.io/specification>), the one Claude Code, Codex, Cursor and
//! Gemini read.
//!
//! A skill is a directory holding a `SKILL.md`: YAML front matter between two `---` lines,
//! then Markdown. The front matter holds `name` (1 to 64 of `a-z`, `0-9` and `-`, no hyphen at
//! either end or twice in a row, equal to the directory's name) and `description` (1 to 1024
//! characters), and may hold `license`, `compatibility` (1 to 500 characters), `metadata` (a
//! map of strings) and `allowed-tools`; any other key is refused, so a misspelt `descripton`
//! does not leave a skill nobody can find. A relative link in the body names a file that
//! exists. A directory named `skills` holds only skills: a subdirectory without a `SKILL.md`
//! is a skill an agent never sees.
//!
//! `flui analyze` runs it over a project's skill directories ([`PROJECT_SKILL_DIRS`]), and
//! `flui analyze --skills <DIR>…` over the directories named; the CLI's tests run it over the
//! skills this repository ships (the templates' and the official packages').

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

/// Where a project keeps its agent skills: the shared location most agents read, Claude
/// Code's, and a package's own `skills/` (what an application's agent reads from a
/// dependency).
pub(crate) const PROJECT_SKILL_DIRS: [&str; 3] = [".agents/skills", ".claude/skills", "skills"];

/// The file that makes a directory a skill.
const SKILL_FILE: &str = "SKILL.md";

/// The longest `name`, in characters.
const NAME_MAX: usize = 64;
/// The longest `description`, in characters.
const DESCRIPTION_MAX: usize = 1024;
/// The longest `compatibility`, in characters.
const COMPATIBILITY_MAX: usize = 500;

/// Directories a walk never enters: build output and version control hold no skill of the
/// project's own.
const SKIPPED_DIRS: [&str; 3] = ["target", ".git", "node_modules"];

/// The front matter the format allows; a key outside it fails to parse.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct FrontMatter {
    name: Option<String>,
    description: Option<String>,
    // Free-form, and read by no rule here: parsed so that its key is accepted.
    #[expect(dead_code, reason = "the format allows the key and sets no rule on it")]
    license: Option<String>,
    compatibility: Option<String>,
    #[expect(dead_code, reason = "the format allows the key and sets no rule on it")]
    metadata: Option<BTreeMap<String, String>>,
    #[expect(dead_code, reason = "the format allows the key and sets no rule on it")]
    allowed_tools: Option<String>,
}

/// One rule a skill breaks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finding {
    /// The `SKILL.md`, or the directory that lacks one.
    pub(crate) path: PathBuf,
    /// What is wrong, in a sentence that starts lowercase.
    pub(crate) message: String,
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path.display(), self.message)
    }
}

/// Every finding for the skills under `root`, in path order. A `root` that does not exist
/// holds no skill and has none.
pub(crate) fn lint(root: &Path) -> Vec<Finding> {
    let mut findings = Vec::new();
    if root.is_file() {
        if root.file_name().is_some_and(|name| name == SKILL_FILE) {
            lint_skill(root, &mut findings);
        }
        return findings;
    }
    walk(root, &mut findings);
    findings
}

/// Every `SKILL.md` under `dir`, and every subdirectory of a `skills` directory without one.
fn walk(dir: &Path, findings: &mut Vec<Finding>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    children.sort();
    let is_skills_dir = dir.file_name().is_some_and(|name| name == "skills");
    for child in children {
        if child.is_dir() {
            let name = child
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            if SKIPPED_DIRS.contains(&name) {
                continue;
            }
            if is_skills_dir && !child.join(SKILL_FILE).is_file() {
                findings.push(Finding {
                    path: child.clone(),
                    message: format!("a directory under `skills` holds no {SKILL_FILE}"),
                });
            }
            walk(&child, findings);
        } else if child.file_name().is_some_and(|name| name == SKILL_FILE) {
            lint_skill(&child, findings);
        }
    }
}

/// The findings for one `SKILL.md`.
fn lint_skill(file: &Path, findings: &mut Vec<Finding>) {
    let mut report = |message: String| {
        findings.push(Finding {
            path: file.to_path_buf(),
            message,
        });
    };
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) => return report(format!("cannot be read: {error}")),
    };
    let Some((front, body)) = split_front_matter(&text) else {
        return report("does not open with YAML front matter between two `---` lines".to_string());
    };
    let matter: FrontMatter = match serde_saphyr::from_str(front) {
        Ok(matter) => matter,
        Err(error) => return report(format!("front matter: {error}")),
    };
    let dir_name = file
        .parent()
        .and_then(Path::file_name)
        .and_then(|name| name.to_str())
        .unwrap_or("");
    match matter.name.as_deref() {
        None => report("front matter has no `name`".to_string()),
        Some(name) => {
            if let Some(problem) = name_problem(name) {
                report(format!("`name: {name}` {problem}"));
            } else if name != dir_name {
                report(format!(
                    "`name: {name}` differs from its directory `{dir_name}`"
                ));
            }
        }
    }
    match matter.description.as_deref().map(str::trim) {
        None | Some("") => report("front matter has no `description`".to_string()),
        Some(description) => {
            let length = description.chars().count();
            if length > DESCRIPTION_MAX {
                report(format!(
                    "`description` is {length} characters, more than {DESCRIPTION_MAX}"
                ));
            }
        }
    }
    if let Some(compatibility) = matter.compatibility.as_deref() {
        let length = compatibility.trim().chars().count();
        if length == 0 || length > COMPATIBILITY_MAX {
            report(format!(
                "`compatibility` is {length} characters, not 1 to {COMPATIBILITY_MAX}"
            ));
        }
    }
    let base = file.parent().unwrap_or(Path::new("."));
    for target in relative_links(body) {
        if !base.join(&target).exists() {
            report(format!("links `{target}`, which does not exist"));
        }
    }
}

/// The front matter and the body of `text`, or `None` when it does not open with a `---` line
/// closed by another.
fn split_front_matter(text: &str) -> Option<(&str, &str)> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let rest = text
        .strip_prefix("---\n")
        .or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

/// Why `name` is not a skill name, or `None` when it is one.
fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() || name.chars().count() > NAME_MAX {
        return Some("is not 1 to 64 characters");
    }
    if !name
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    {
        return Some("holds a character other than `a-z`, `0-9` and `-`");
    }
    if name.starts_with('-') || name.ends_with('-') {
        return Some("starts or ends with a hyphen");
    }
    if name.contains("--") {
        return Some("holds two hyphens in a row");
    }
    None
}

/// The targets of the body's inline Markdown links that name a file beside the skill: not a
/// URL, not an anchor of the same file, and outside fenced code. A target's `#fragment` is
/// dropped.
fn relative_links(body: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut fence: Option<&str> = None;
    for line in body.lines() {
        let trimmed = line.trim_start();
        let marker = if trimmed.starts_with("```") {
            Some("```")
        } else if trimmed.starts_with("~~~") {
            Some("~~~")
        } else {
            None
        };
        if let Some(marker) = marker {
            match fence {
                None => fence = Some(marker),
                Some(open) if open == marker => fence = None,
                Some(_) => {}
            }
            continue;
        }
        if fence.is_some() {
            continue;
        }
        let mut rest = line;
        while let Some(start) = rest.find("](") {
            rest = &rest[start + 2..];
            let Some(end) = rest.find(')') else {
                break;
            };
            let target = rest[..end].trim();
            rest = &rest[end + 1..];
            // A title after the target: `[a](file.md "Title")`.
            let target = target.split_whitespace().next().unwrap_or("");
            let target = target.trim_start_matches('<').trim_end_matches('>');
            let path = target.split('#').next().unwrap_or("");
            if path.is_empty() || path.contains("://") || path.starts_with("mailto:") {
                continue;
            }
            targets.push(path.to_string());
        }
    }
    targets
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(root: &Path, dir: &str, text: &str) -> PathBuf {
        let path = root.join(dir);
        fs::create_dir_all(&path).expect("a skill directory");
        let file = path.join(SKILL_FILE);
        fs::write(&file, text).expect("a SKILL.md");
        file
    }

    fn messages(root: &Path) -> Vec<String> {
        lint(root).into_iter().map(|f| f.message).collect()
    }

    /// Every skill this repository ships or uses: the ones `flui create` writes, the official
    /// packages', and the repository's own.
    #[test]
    fn the_repository_skills_pass_the_lint() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("BUG: flui-cli sits two levels below the workspace root");
        let mut roots = vec![
            root.join("crates/flui-cli/src/templates/skills"),
            root.join(".claude/skills"),
        ];
        let packages = fs::read_dir(root.join("packages")).expect("the packages directory");
        roots.extend(packages.filter_map(|entry| Some(entry.ok()?.path().join("skills"))));
        let mut seen = 0;
        for dir in &roots {
            seen += usize::from(dir.is_dir());
            let findings = lint(dir);
            assert!(findings.is_empty(), "{findings:#?}");
        }
        assert!(seen >= 3, "the skill directories moved: {roots:#?}");
    }

    #[test]
    fn a_skill_in_the_format_has_no_finding() {
        let root = tempfile::tempdir().expect("a temporary directory");
        skill(
            root.path(),
            "skills/drive-app",
            "---\nname: drive-app\ndescription: >-\n  Drive the running app. Use when asked\n  to click.\nlicense: MIT\ncompatibility: Needs flui on PATH\nmetadata:\n  version: \"1\"\nallowed-tools: Bash(flui:*)\n---\n\n# Drive\n\nSee [the guide](guide.md#top), [the site](https://example.com) and [here](#drive).\n\n```md\n[a](missing.md)\n```\n",
        );
        fs::write(root.path().join("skills/drive-app/guide.md"), "# Guide\n").expect("a file");
        assert_eq!(messages(root.path()), Vec::<String>::new());
    }

    #[test]
    fn each_rule_reports_its_finding() {
        let cases: [(&str, &str, &str); 11] = [
            (
                "a",
                "# no front matter\n",
                "does not open with YAML front matter",
            ),
            (
                "b",
                "---\nname: b\ndescription: d\n",
                "does not open with YAML front matter",
            ),
            (
                "c",
                "---\ndescription: d\n---\n",
                "front matter has no `name`",
            ),
            (
                "d",
                "---\nname: d\n---\n",
                "front matter has no `description`",
            ),
            (
                "e",
                "---\nname: e\ndescription: \"  \"\n---\n",
                "front matter has no `description`",
            ),
            (
                "f",
                "---\nname: F\ndescription: d\n---\n",
                "holds a character other than",
            ),
            (
                "g",
                "---\nname: -g\ndescription: d\n---\n",
                "starts or ends with a hyphen",
            ),
            (
                "h--i",
                "---\nname: h--i\ndescription: d\n---\n",
                "two hyphens in a row",
            ),
            (
                "j",
                "---\nname: k\ndescription: d\n---\n",
                "differs from its directory `j`",
            ),
            ("l", "---\nname: l\ndescripton: d\n---\n", "front matter: "),
            (
                "m",
                "---\nname: m\ndescription: d\n---\n[x](gone.md)\n",
                "links `gone.md`",
            ),
        ];
        for (dir, text, expected) in cases {
            let root = tempfile::tempdir().expect("a temporary directory");
            skill(root.path(), dir, text);
            let found = messages(root.path());
            assert!(
                found.len() == 1 && found[0].contains(expected),
                "{dir}: expected one finding with {expected:?}, got {found:?}"
            );
        }
    }

    #[test]
    fn the_lengths_are_counted_in_characters() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let long_name = "a".repeat(NAME_MAX + 1);
        skill(
            root.path(),
            &long_name,
            &format!("---\nname: {long_name}\ndescription: d\n---\n"),
        );
        let fits = "é".repeat(DESCRIPTION_MAX);
        skill(
            root.path(),
            "fits",
            &format!("---\nname: fits\ndescription: {fits}\n---\n"),
        );
        let over = "é".repeat(DESCRIPTION_MAX + 1);
        skill(
            root.path(),
            "over",
            &format!("---\nname: over\ndescription: {over}\n---\n"),
        );
        let compat = "c".repeat(COMPATIBILITY_MAX + 1);
        skill(
            root.path(),
            "wide",
            &format!("---\nname: wide\ndescription: d\ncompatibility: {compat}\n---\n"),
        );
        assert_eq!(
            messages(root.path()),
            [
                "`name: aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa` is not 1 to 64 characters".to_string(),
                format!("`description` is {} characters, more than {DESCRIPTION_MAX}", DESCRIPTION_MAX + 1),
                format!("`compatibility` is {} characters, not 1 to {COMPATIBILITY_MAX}", COMPATIBILITY_MAX + 1),
            ]
        );
    }

    #[test]
    fn a_directory_under_skills_without_a_skill_file_is_reported() {
        let root = tempfile::tempdir().expect("a temporary directory");
        fs::create_dir_all(root.path().join("skills/empty")).expect("a directory");
        fs::create_dir_all(root.path().join("target/skills/built")).expect("a directory");
        let found = lint(root.path());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].path.ends_with("skills/empty"));
    }

    #[test]
    fn a_crlf_file_and_a_missing_root_are_read() {
        let root = tempfile::tempdir().expect("a temporary directory");
        skill(
            root.path(),
            "crlf",
            "---\r\nname: crlf\r\ndescription: d\r\n---\r\nbody\r\n",
        );
        assert_eq!(messages(root.path()), Vec::<String>::new());
        assert_eq!(lint(&root.path().join("absent")), Vec::<Finding>::new());
    }
}
