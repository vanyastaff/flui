//! The agent-skill lint: every `SKILL.md` under a directory checked against the Agent Skills
//! format (<https://agentskills.io/specification>).
//!
//! A skill is a directory holding a `SKILL.md`: YAML front matter between two `---` lines,
//! then Markdown. The front matter holds `name` (1 to 64 of `a-z`, `0-9` and `-`, no hyphen at
//! either end or twice in a row, equal to the directory's name) and `description` (1 to 1024
//! characters), and may hold `license`, `compatibility` (1 to 500 characters), `metadata` (a
//! map of strings) and `allowed-tools` (a string). A skill under `.claude/skills` is Claude
//! Code's, whose front matter adds its own keys (`argument-hint`, `model`, a list of
//! `allowed-tools`, …): there the keys outside the format are accepted and only `name` and
//! `description` are held to it. Anywhere else any other key is refused, so a key spelt wrong
//! (`desc` for `description`) does not leave a skill nobody can find.
//!
//! A relative link in the body names a file that exists; in a skill of the format it stays
//! inside the skill's directory, its links followed, since a skill is copied as one directory.
//! A directory named `skills` that holds a skill holds only skills: a subdirectory without a
//! `SKILL.md` is a skill an agent never sees. A walk does not follow a link to a directory, so a
//! link cycle ends; a skill reached only through such a link is checked where it lives, or by
//! naming the link.
//!
//! `flui analyze` runs it over a project's skill directories ([`PROJECT_SKILL_DIRS`]), and
//! `flui analyze --skills <PATH>…` over the paths named (a `SKILL.md` or a directory), each of
//! which has to hold a skill; the CLI's tests run it over the skills this repository ships
//! and uses.

use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use serde_json::Value;

/// Where a project keeps its agent skills: the shared location most agents read, Claude
/// Code's, and the `skills/` a package ships beside its sources.
pub(crate) const PROJECT_SKILL_DIRS: [&str; 3] = [".agents/skills", ".claude/skills", "skills"];

/// The file that makes a directory a skill.
const SKILL_FILE: &str = "SKILL.md";

/// The longest `name`, in characters.
const NAME_MAX: usize = 64;
/// The longest `description`, in characters.
const DESCRIPTION_MAX: usize = 1024;
/// The longest `compatibility`, in characters.
const COMPATIBILITY_MAX: usize = 500;
/// The largest `SKILL.md` read, in bytes: an agent loads the whole file into its context, and
/// the format asks for a body under 500 lines.
const SKILL_FILE_MAX_BYTES: u64 = 256 * 1024;

/// Directories a walk never enters: build output and version control hold no skill of the
/// project's own.
const SKIPPED_DIRS: [&str; 3] = ["target", ".git", "node_modules"];

/// The front matter's keys, with the ones the format does not name kept apart.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
struct FrontMatter {
    name: Option<String>,
    description: Option<String>,
    // Free-form, and read by no rule here.
    #[expect(dead_code, reason = "the format allows the key and sets no rule on it")]
    license: Option<String>,
    compatibility: Option<String>,
    metadata: Option<Value>,
    allowed_tools: Option<Value>,
    #[serde(flatten)]
    other: BTreeMap<String, Value>,
}

/// Whose rules a `SKILL.md` follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Dialect {
    /// The Agent Skills format, every key held.
    AgentSkills,
    /// Claude Code's, under `.claude/skills`: the format's `name` and `description`, and keys
    /// of its own.
    ClaudeCode,
}

impl Dialect {
    /// The dialect of the `SKILL.md` at `file`: Claude Code's when a directory above it is
    /// `.claude/skills`.
    fn of(file: &Path) -> Self {
        let names: Vec<&std::ffi::OsStr> = file
            .components()
            .filter_map(|component| match component {
                Component::Normal(name) => Some(name),
                _ => None,
            })
            .collect();
        let claude = names
            .windows(2)
            .any(|pair| pair[0] == ".claude" && pair[1] == "skills");
        if claude {
            Self::ClaudeCode
        } else {
            Self::AgentSkills
        }
    }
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

/// What a lint of one or more roots found.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    /// The `SKILL.md` files read.
    pub(crate) skills: usize,
    /// The rules they break, in path order.
    pub(crate) findings: Vec<Finding>,
}

impl Report {
    fn push(&mut self, path: PathBuf, message: String) {
        self.findings.push(Finding { path, message });
    }
}

/// The skills under each of a project's `roots`. A root that does not exist holds no skill and
/// has no finding, one that cannot be read is one; one reached twice (a link from `.claude/skills`
/// to `.agents/skills`) is read
/// once.
pub(crate) fn lint_project(roots: &[PathBuf]) -> Report {
    let mut report = Report::default();
    let mut seen: Vec<PathBuf> = Vec::new();
    for root in roots {
        let canonical = match fs::canonicalize(root) {
            Ok(canonical) => canonical,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                report.push(root.clone(), format!("cannot be read: {error}"));
                continue;
            }
        };
        if seen.contains(&canonical) {
            continue;
        }
        seen.push(canonical);
        lint_root(root, &mut report);
    }
    report
}

/// The skills under each root a person named: a root that does not exist, a file that is not a
/// `SKILL.md`, and a directory that holds no skill are findings, so a mistyped path does not
/// pass for a checked one.
pub(crate) fn lint_named(roots: &[PathBuf]) -> Report {
    let mut report = Report::default();
    for root in roots {
        let before = report.skills;
        if !root.exists() {
            report.push(root.clone(), "does not exist".to_string());
            continue;
        }
        if root.is_file() && root.file_name().is_none_or(|name| name != SKILL_FILE) {
            report.push(
                root.clone(),
                format!("is neither a {SKILL_FILE} nor a directory"),
            );
            continue;
        }
        lint_root(root, &mut report);
        if report.skills == before {
            report.push(root.clone(), format!("holds no {SKILL_FILE}"));
        }
    }
    report
}

/// The skills under `root`, a directory or a `SKILL.md`, read from its canonical path so that
/// `.` and `..` have the name of the directory they are.
fn lint_root(root: &Path, report: &mut Report) {
    let root = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    if root.is_file() {
        if root.file_name().is_some_and(|name| name == SKILL_FILE) {
            lint_skill(&root, report);
        }
        return;
    }
    walk(&root, report);
}

/// Every `SKILL.md` under `dir`, and every subdirectory of a `skills` directory that holds a
/// skill but not one of its own. A link to a directory is not followed.
fn walk(dir: &Path, report: &mut Report) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => return report.push(dir.to_path_buf(), format!("cannot be read: {error}")),
    };
    let mut children: Vec<(PathBuf, fs::FileType)> = Vec::new();
    for entry in entries {
        match entry.and_then(|entry| Ok((entry.path(), entry.file_type()?))) {
            Ok(child) => children.push(child),
            Err(error) => report.push(
                dir.to_path_buf(),
                format!("holds an entry that cannot be read: {error}"),
            ),
        }
    }
    children.sort_by(|a, b| a.0.cmp(&b.0));
    let holds_skills = dir.file_name().is_some_and(|name| name == "skills")
        && children
            .iter()
            .any(|(child, kind)| kind.is_dir() && child.join(SKILL_FILE).is_file());
    for (child, kind) in children {
        if kind.is_dir() {
            if child
                .file_name()
                .is_some_and(|name| SKIPPED_DIRS.iter().any(|skipped| name == *skipped))
            {
                continue;
            }
            if holds_skills && !child.join(SKILL_FILE).is_file() {
                report.push(
                    child.clone(),
                    format!("a directory under `skills` holds no {SKILL_FILE}"),
                );
            }
            walk(&child, report);
        } else if child.file_name().is_some_and(|name| name == SKILL_FILE) && child.is_file() {
            lint_skill(&child, report);
        }
    }
}

/// The findings for one `SKILL.md`.
fn lint_skill(file: &Path, report: &mut Report) {
    report.skills += 1;
    let mut found = |message: String| report.push(file.to_path_buf(), message);
    match fs::metadata(file) {
        Ok(metadata) if metadata.len() > SKILL_FILE_MAX_BYTES => {
            return found(format!(
                "is {} bytes, more than {SKILL_FILE_MAX_BYTES}",
                metadata.len()
            ));
        }
        Ok(_) => {}
        Err(error) => return found(format!("cannot be read: {error}")),
    }
    let text = match fs::read_to_string(file) {
        Ok(text) => text,
        Err(error) => return found(format!("cannot be read: {error}")),
    };
    let Some((front, body)) = split_front_matter(&text) else {
        return found("does not open with YAML front matter between two `---` lines".to_string());
    };
    let matter: FrontMatter = match serde_saphyr::from_str(front) {
        Ok(matter) => matter,
        Err(error) => return found(format!("front matter: {error}")),
    };
    let dialect = Dialect::of(file);
    let dir_name = file
        .parent()
        .and_then(Path::file_name)
        .map_or_else(Default::default, |name| name.to_string_lossy());
    match matter.name.as_deref() {
        None => found("front matter has no `name`".to_string()),
        Some(name) => {
            if let Some(problem) = name_problem(name) {
                found(format!("`name: {name}` {problem}"));
            } else if name != dir_name {
                found(format!(
                    "`name: {name}` differs from its directory `{dir_name}`"
                ));
            }
        }
    }
    match matter.description.as_deref().map(str::trim) {
        None | Some("") => found("front matter has no `description`".to_string()),
        Some(description) => {
            let length = description.chars().count();
            if length > DESCRIPTION_MAX {
                found(format!(
                    "`description` is {length} characters, more than {DESCRIPTION_MAX}"
                ));
            }
        }
    }
    if dialect == Dialect::AgentSkills {
        if let Some(compatibility) = matter.compatibility.as_deref() {
            let length = compatibility.trim().chars().count();
            if length == 0 || length > COMPATIBILITY_MAX {
                found(format!(
                    "`compatibility` is {length} characters, not 1 to {COMPATIBILITY_MAX}"
                ));
            }
        }
        let strings = |value: &Value| {
            value
                .as_object()
                .is_some_and(|map| map.values().all(Value::is_string))
        };
        if matter
            .metadata
            .as_ref()
            .is_some_and(|value| !strings(value))
        {
            found("`metadata` is not a map of strings".to_string());
        }
        if matter
            .allowed_tools
            .as_ref()
            .is_some_and(|value| !value.is_string())
        {
            found("`allowed-tools` is not a string".to_string());
        }
        for key in matter.other.keys() {
            found(format!("front matter key `{key}` is not in the format"));
        }
    }
    let base = file.parent().unwrap_or(Path::new("."));
    let skill_dir = base.canonicalize().ok();
    for target in link_targets(body) {
        let path = Path::new(&target);
        let resolved = base.join(path);
        if path.has_root() {
            found(format!("links the absolute path `{target}`"));
        } else if dialect == Dialect::AgentSkills
            && (leaves_its_directory(path) || resolves_outside(&resolved, skill_dir.as_deref()))
        {
            found(format!("links `{target}`, outside its skill's directory"));
        } else if !resolved.exists() {
            found(format!("links `{target}`, which does not exist"));
        }
    }
}

/// Whether `path` exists and, its links followed, lies outside `skill_dir`: a link inside the
/// skill that points out of it carries the file outside the copy an agent installs.
fn resolves_outside(path: &Path, skill_dir: Option<&Path>) -> bool {
    skill_dir.is_some_and(|skill_dir| {
        path.canonicalize()
            .is_ok_and(|resolved| !resolved.starts_with(skill_dir))
    })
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
        if line.trim_end() == "---" {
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

/// Whether `path`, relative to a skill's directory, goes above it.
fn leaves_its_directory(path: &Path) -> bool {
    let mut depth: usize = 0;
    for component in path.components() {
        match component {
            Component::ParentDir => match depth.checked_sub(1) {
                Some(up) => depth = up,
                None => return true,
            },
            Component::Normal(_) => depth += 1,
            Component::CurDir | Component::RootDir | Component::Prefix(_) => {}
        }
    }
    false
}

/// A fence of code: its character and how many open it (CommonMark: a fence closes with at
/// least as many of the same character).
#[derive(Debug, Clone, Copy)]
struct Fence {
    marker: char,
    length: usize,
}

impl Fence {
    /// The fence `line` opens, when it opens one: three or more backticks or tildes after at
    /// most three spaces, where a backtick fence's info string holds no backtick (CommonMark
    /// 4.5; such a line is a code span).
    fn opening(line: &str) -> Option<Self> {
        let (fence, info) = Self::split(line)?;
        (fence.marker != '`' || !info.contains('`')).then_some(fence)
    }

    /// Whether `line` closes this fence: the same character, at least as many, after at most
    /// three spaces, and nothing but spaces after it.
    fn closed_by(self, line: &str) -> bool {
        Self::split(line).is_some_and(|(fence, info)| {
            fence.marker == self.marker && fence.length >= self.length && info.trim().is_empty()
        })
    }

    /// The fence a line starts with and the text after it.
    fn split(line: &str) -> Option<(Self, &str)> {
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent > 3 {
            return None;
        }
        let trimmed = &line[indent..];
        let marker = trimmed.chars().next().filter(|c| *c == '`' || *c == '~')?;
        let length = trimmed.chars().take_while(|c| *c == marker).count();
        // The marker is one byte, so `length` characters are `length` bytes.
        (length >= 3).then(|| (Self { marker, length }, &trimmed[length..]))
    }
}

/// The local files the body's inline Markdown links name, outside fenced code and code spans:
/// not a URL or another scheme, not an anchor of the same file, with the `#fragment` and the
/// `?query` dropped and percent-escapes decoded.
fn link_targets(body: &str) -> Vec<String> {
    let mut targets = Vec::new();
    let mut open: Option<Fence> = None;
    for line in body.lines() {
        if let Some(opened) = open {
            if opened.closed_by(line) {
                open = None;
            }
            continue;
        }
        if let Some(fence) = Fence::opening(line) {
            open = Some(fence);
            continue;
        }
        let prose = without_code_spans(line);
        let mut rest = prose.as_str();
        while let Some(start) = rest.find("](") {
            rest = &rest[start + 2..];
            let (target, after) = link_destination(rest);
            rest = after;
            let path = target.split(['#', '?']).next().unwrap_or("");
            if path.is_empty() || has_scheme(path) {
                continue;
            }
            targets.push(percent_decoded(path));
        }
    }
    targets
}

/// `line` with each code span replaced by a space: a backtick run closes only on a run of the
/// same length.
fn without_code_spans(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(start) = rest.find('`') {
        out.push_str(&rest[..start]);
        let run = rest[start..].chars().take_while(|c| *c == '`').count();
        let after = &rest[start + run..];
        let closing = "`".repeat(run);
        let mut search = after;
        let mut consumed = 0;
        let mut closed = None;
        while let Some(at) = search.find(&closing) {
            let next_run = search[at..].chars().take_while(|c| *c == '`').count();
            if next_run == run {
                closed = Some(consumed + at + run);
                break;
            }
            consumed += at + next_run;
            search = &search[at + next_run..];
        }
        if let Some(end) = closed {
            out.push(' ');
            rest = &after[end..];
        } else {
            out.push_str(&rest[start..start + run]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The destination at the start of `rest` (after a link's `](`), and what follows the link:
/// `<…>` up to its `>`, or up to the first space or the `)` that balances; then a title in
/// quotes or parentheses, which may hold any bracket, and the `)` that closes the link. A `<`
/// that no `>` closes makes no link (CommonMark 6.3).
fn link_destination(rest: &str) -> (&str, &str) {
    let rest = rest.trim_start();
    let (target, tail) = if let Some(inner) = rest.strip_prefix('<') {
        let Some(end) = inner
            .find(['>', '\n'])
            .filter(|end| inner[*end..].starts_with('>'))
        else {
            return ("", inner);
        };
        (&inner[..end], &inner[end + 1..])
    } else {
        let mut depth: usize = 0;
        let mut end = rest.len();
        for (at, c) in rest.char_indices() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => {
                    end = at;
                    break;
                }
                ')' => depth -= 1,
                c if c.is_whitespace() => {
                    end = at;
                    break;
                }
                _ => {}
            }
        }
        (&rest[..end], &rest[end..])
    };
    let tail = tail.trim_start();
    let closer = match tail.chars().next() {
        Some('"') => Some('"'),
        Some('\'') => Some('\''),
        Some('(') => Some(')'),
        _ => None,
    };
    // The opening quote or parenthesis is one byte.
    let tail = closer.map_or(tail, |closer| {
        tail[1..]
            .find(closer)
            .map_or("", |close| &tail[1 + close + 1..])
    });
    let after = tail.find(')').map_or("", |close| &tail[close + 1..]);
    (target, after)
}

/// Whether `target` opens with a URI scheme (`https:`, `mailto:`, `tel:`, `data:`, …).
fn has_scheme(target: &str) -> bool {
    let Some(colon) = target.find(':') else {
        return false;
    };
    let scheme = &target[..colon];
    // A one-letter "scheme" is a Windows drive (`C:\x`); CommonMark's schemes are 2 to 32 long.
    if !(2..=32).contains(&scheme.len()) {
        return false;
    }
    scheme
        .chars()
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

/// `path` with its `%XX` escapes decoded; an escape that is not one, or bytes that are not
/// UTF-8, stay as written.
fn percent_decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%')
            .then(|| path.get(at + 1..at + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = escaped {
            out.push(byte);
            at += 3;
        } else {
            out.push(bytes[at]);
            at += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| path.to_string())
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

    fn lint(root: &Path) -> Vec<Finding> {
        lint_project(&[root.to_path_buf()]).findings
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
            assert!(
                !dir.is_dir() || lint_named(std::slice::from_ref(dir)).skills > 0,
                "{dir:?}"
            );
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
        let cases: [(&str, &str, &str); 25] = [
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
            (
                "l",
                "---\nname: l\ndescription: d\ndesc: d\n---\n",
                "front matter key `desc` is not in the format",
            ),
            ("n", "---\nname: [n\n---\n", "front matter: "),
            (
                "o",
                "---\nname: o\ndescription: d\nmetadata:\n  version: 1\n---\n",
                "`metadata` is not a map of strings",
            ),
            (
                "p",
                "---\nname: p\ndescription: d\nallowed-tools: [Read]\n---\n",
                "`allowed-tools` is not a string",
            ),
            (
                "q",
                "---\nname: q\ndescription: d\n---\n[x](../outside.md)\n",
                "outside its skill",
            ),
            (
                "r",
                "---\nname: r\ndescription: d\n---\n[x](/etc/passwd)\n",
                "links the absolute path `/etc/passwd`",
            ),
            (
                "s",
                "---\nname: \"\"\ndescription: d\n---\n",
                "is not 1 to 64 characters",
            ),
            (
                "t",
                "---\nname: t\ndescription: d\ncompatibility: \" \"\n---\n",
                "`compatibility` is 0 characters",
            ),
            (
                "m",
                "---\nname: m\ndescription: d\n---\n[x](gone.md)\n",
                "links `gone.md`",
            ),
            (
                "x-",
                "---\nname: x-\ndescription: d\n---\n",
                "starts or ends with a hyphen",
            ),
            (
                "u",
                "---\nname: u\ndescription: d\nmetadata:\n  version: \"1\"\n  build: 2\n---\n",
                "`metadata` is not a map of strings",
            ),
            (
                ".claude/tools/v",
                "---\nname: v\ndescription: d\nmodel: sonnet\n---\n",
                "front matter key `model` is not in the format",
            ),
            (
                "w",
                "---\nname: w\ndescription: d\nmetadata: text\n---\n",
                "`metadata` is not a map of strings",
            ),
            (
                "y",
                "---\nname: y\ndescription: d\n---\n[x](%2e%2e/outside.md)\n",
                "links `../outside.md`, outside its skill",
            ),
            (
                "z",
                "---\nname: z\ndescription: d\n---\n[x](%2Fetc%2Fpasswd)\n",
                "links the absolute path `/etc/passwd`",
            ),
            (
                "1",
                "---\nname: 1\ndescription: d\nmetadata:\n  build: 2\n---\n",
                "`metadata` is not a map of strings",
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
        skill(
            root.path(),
            "skills/full",
            "---\nname: full\ndescription: d\n---\n",
        );
        fs::create_dir_all(root.path().join("game/skills/levels")).expect("a directory");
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
        skill(
            root.path(),
            "bom",
            "\u{feff}---\nname: bom\ndescription: d\n--- \nbody\n",
        );
        assert_eq!(messages(root.path()), Vec::<String>::new());
    }

    /// A root a person names is checked: one that does not exist, a file that is not a skill
    /// and a directory with no skill are findings, and `.` has the name of its directory.
    #[test]
    fn a_named_root_that_holds_no_skill_is_a_finding() {
        let root = tempfile::tempdir().expect("a temporary directory");
        fs::write(root.path().join("README.md"), "# Readme\n").expect("a file");
        fs::create_dir_all(root.path().join("empty")).expect("a directory");
        let file = skill(root.path(), "dot", "---\nname: dot\ndescription: d\n---\n");
        let report = lint_named(&[
            root.path().join("skils"),
            root.path().join("README.md"),
            root.path().join("empty"),
            file.clone(),
            file.parent().expect("the skill's directory").join("."),
        ]);
        let found: Vec<String> = report.findings.iter().map(|f| f.message.clone()).collect();
        assert_eq!(
            found,
            [
                "does not exist".to_string(),
                format!("is neither a {SKILL_FILE} nor a directory"),
                format!("holds no {SKILL_FILE}"),
            ]
        );
        assert_eq!(report.skills, 2, "the file and `.` are both read");
    }

    /// A walk does not follow a link to a directory, and a project root reached twice is read
    /// once.
    #[cfg(unix)]
    #[test]
    fn a_linked_directory_is_read_once() {
        let root = tempfile::tempdir().expect("a temporary directory");
        skill(
            root.path(),
            ".agents/skills/one",
            "---\nname: one\ndescription: d\n---\n",
        );
        std::os::unix::fs::symlink(root.path(), root.path().join(".agents/skills/one/loop"))
            .expect("a link back to the root");
        fs::create_dir_all(root.path().join(".claude")).expect("a directory");
        std::os::unix::fs::symlink(
            root.path().join(".agents/skills"),
            root.path().join(".claude/skills"),
        )
        .expect("a link to the shared skills");
        let roots: Vec<PathBuf> = PROJECT_SKILL_DIRS
            .iter()
            .map(|dir| root.path().join(dir))
            .collect();
        let report = lint_project(&roots);
        assert_eq!(
            report,
            Report {
                skills: 1,
                findings: Vec::new()
            }
        );
    }

    /// A link target inside the skill that a symbolic link carries out of it is outside the
    /// skill, as `../` is.
    #[cfg(unix)]
    #[test]
    fn a_target_a_link_carries_outside_is_outside_its_skill() {
        let root = tempfile::tempdir().expect("a temporary directory");
        skill(
            root.path(),
            "one",
            "---\nname: one\ndescription: d\n---\n[x](shared/notes.md) [y](own.md)\n",
        );
        fs::create_dir_all(root.path().join("shared")).expect("a directory");
        fs::write(root.path().join("shared/notes.md"), "").expect("a file");
        fs::write(root.path().join("one/own.md"), "").expect("a file");
        std::os::unix::fs::symlink(root.path().join("shared"), root.path().join("one/shared"))
            .expect("a link out of the skill");
        assert_eq!(
            messages(root.path()),
            ["links `shared/notes.md`, outside its skill's directory"]
        );
    }
    /// Claude Code's own keys are accepted under `.claude/skills` and refused elsewhere.
    #[test]
    fn claude_code_keys_are_accepted_only_under_its_directory() {
        let text = "---\nname: run\ndescription: d\nargument-hint: \"[path]\"\nallowed-tools: [Read, Grep]\nmodel: sonnet\n---\n[up](../../docs.md)\n";
        let root = tempfile::tempdir().expect("a temporary directory");
        skill(root.path(), ".claude/skills/run", text);
        fs::write(root.path().join(".claude/docs.md"), "# Docs\n").expect("a file");
        skill(root.path(), ".agents/skills/run", text);
        let found = lint(root.path());
        let messages: Vec<&str> = found.iter().map(|f| f.message.as_str()).collect();
        assert_eq!(
            messages,
            [
                "`allowed-tools` is not a string",
                "front matter key `argument-hint` is not in the format",
                "front matter key `model` is not in the format",
                "links `../../docs.md`, outside its skill's directory",
            ]
        );
    }

    /// The forms of a link: code spans, a longer fence around a shorter one, a tilde fence,
    /// parentheses inside a target, `<…>`, a title, a query, a percent escape and other
    /// schemes.
    #[test]
    fn only_local_link_targets_are_checked() {
        let body = "\
`handlers[i](ctx)` and ``a ` b](c)``
````md
```
[x](inside.md)
```
````
~~~
[y](tilde.md)
~~~
[a](file(1).md) [b](<my file.md>) [c](file.md \"Title\") [d](file.md?raw=1)
[e](my%20file.md) [f](mailto:a@b.c) [g](tel:+1) [h](data:text/plain,x) [i](#top)
[j](gone.md)
";
        assert_eq!(
            link_targets(body),
            [
                "file(1).md",
                "my file.md",
                "file.md",
                "file.md",
                "my file.md",
                "gone.md"
            ]
        );
    }

    /// A `compatibility` is counted in characters too.
    #[test]
    fn compatibility_is_counted_in_characters() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let fits = "é".repeat(COMPATIBILITY_MAX);
        skill(
            root.path(),
            "fits",
            &format!("---\nname: fits\ndescription: d\ncompatibility: {fits}\n---\n"),
        );
        assert_eq!(messages(root.path()), Vec::<String>::new());
    }

    /// A file larger than an agent should load is refused before it is read.
    #[test]
    fn an_oversized_skill_is_refused() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let padding = "x".repeat(usize::try_from(SKILL_FILE_MAX_BYTES).expect("a small bound"));
        skill(
            root.path(),
            "big",
            &format!("---\nname: big\ndescription: d\n---\n{padding}\n"),
        );
        let found = messages(root.path());
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].contains("bytes, more than"), "{found:?}");
    }

    #[test]
    fn a_finding_displays_its_path_and_message() {
        let finding = Finding {
            path: PathBuf::from("skills/a/SKILL.md"),
            message: "is bad".to_string(),
        };
        assert_eq!(finding.to_string(), "skills/a/SKILL.md: is bad");
    }

    #[test]
    fn names_are_held_at_their_limits() {
        let at_limit = "a".repeat(NAME_MAX);
        let past_limit = "a".repeat(NAME_MAX + 1);
        assert_eq!(name_problem(&at_limit), None);
        assert!(name_problem(&past_limit).is_some());
        for accepted in ["a1", "1", "a-1", "0a"] {
            assert_eq!(name_problem(accepted), None, "{accepted}");
        }
        for refused in ["-a", "a-", "-", "a--b", "A", "a_b"] {
            assert!(name_problem(refused).is_some(), "{refused}");
        }
    }

    /// A file of exactly the largest size is read.
    #[test]
    fn a_skill_of_exactly_the_size_limit_is_read() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let head = "---\nname: exact\ndescription: d\n---\n";
        let padding =
            "x".repeat(usize::try_from(SKILL_FILE_MAX_BYTES).expect("a small bound") - head.len());
        let file = skill(root.path(), "exact", &format!("{head}{padding}"));
        assert_eq!(
            fs::metadata(&file).expect("metadata").len(),
            SKILL_FILE_MAX_BYTES
        );
        assert_eq!(messages(root.path()), Vec::<String>::new());
    }

    #[test]
    fn a_walk_skips_build_directories_and_goes_on_past_other_siblings() {
        let root = tempfile::tempdir().expect("a temporary directory");
        for skipped in SKIPPED_DIRS {
            skill(
                root.path(),
                &format!("{skipped}/bad"),
                "# no front matter\n",
            );
        }
        fs::create_dir_all(root.path().join("alpha")).expect("a directory");
        fs::write(root.path().join("README.md"), "# Readme\n").expect("a file");
        skill(
            root.path(),
            "zeta/ok",
            "---\nname: ok\ndescription: d\n---\n",
        );
        fs::create_dir_all(root.path().join("game/levels")).expect("a directory");
        skill(
            root.path(),
            "game/one",
            "---\nname: one\ndescription: d\n---\n",
        );
        let report = lint_project(&[root.path().to_path_buf()]);
        assert_eq!(report.findings, Vec::<Finding>::new());
        assert_eq!(report.skills, 2);
    }

    #[test]
    fn findings_come_out_in_path_order() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let dirs: Vec<String> = (0..12).map(|n| format!("s{n:02}")).collect();
        for dir in &dirs {
            skill(root.path(), dir, "# no front matter\n");
        }
        let paths: Vec<PathBuf> = lint(root.path()).into_iter().map(|f| f.path).collect();
        let mut sorted = paths.clone();
        sorted.sort();
        assert_eq!(paths.len(), dirs.len());
        assert_eq!(paths, sorted);
    }

    /// A root that is missing or already read does not stop the roots after it, and a root that
    /// is a file other than a `SKILL.md` is no skill.
    #[test]
    fn a_project_lint_goes_on_past_a_missing_or_repeated_root() {
        let root = tempfile::tempdir().expect("a temporary directory");
        let one = skill(root.path(), "one", "---\nname: one\ndescription: d\n---\n");
        let two = skill(root.path(), "two", "---\nname: two\ndescription: d\n---\n");
        let one_dir = one.parent().expect("a directory").to_path_buf();
        let two_dir = two.parent().expect("a directory").to_path_buf();
        let report = lint_project(&[
            root.path().join("absent"),
            one_dir.clone(),
            one_dir.join("."),
            two_dir,
        ]);
        assert_eq!(report.skills, 2);
        fs::write(root.path().join("README.md"), "# Readme\n").expect("a file");
        assert_eq!(
            lint_project(&[root.path().join("README.md")]),
            Report::default()
        );
        assert_eq!(lint_project(&[one]).skills, 1, "a SKILL.md root is read");
        // A root under a file cannot be read: a finding, not a skipped root.
        let under_a_file = lint_project(&[root.path().join("README.md").join("skills")]);
        assert_eq!(
            under_a_file
                .findings
                .iter()
                .map(|finding| finding.message.starts_with("cannot be read"))
                .collect::<Vec<bool>>(),
            [true]
        );
    }

    /// An entry named `SKILL.md` that is not a file holds no skill.
    #[cfg(unix)]
    #[test]
    fn a_linked_directory_named_like_a_skill_file_is_no_skill() {
        let root = tempfile::tempdir().expect("a temporary directory");
        fs::create_dir_all(root.path().join("real")).expect("a directory");
        std::os::unix::fs::symlink(root.path().join("real"), root.path().join("SKILL.md"))
            .expect("a link named like a skill file");
        assert_eq!(
            lint_project(&[root.path().to_path_buf()]),
            Report::default()
        );
    }

    #[test]
    fn a_path_leaves_its_directory_only_above_the_start() {
        for stays in ["a/b", "./a", "a/../b", "a/b/../../c", "a/b/../c/../../x"] {
            assert!(!leaves_its_directory(Path::new(stays)), "{stays}");
        }
        for leaves in ["..", "../a", "a/../../x", "a/b/../../.."] {
            assert!(leaves_its_directory(Path::new(leaves)), "{leaves}");
        }
    }

    #[test]
    fn a_fence_opens_after_at_most_three_spaces() {
        for fence in ["```", "   ```", "~~~~", "   ~~~ md", "~~~ a`b"] {
            assert!(Fence::opening(fence).is_some(), "{fence:?}");
        }
        for not_fence in ["    ```", "``", "~~", "text ```", "", "  ", "```a`b"] {
            assert!(Fence::opening(not_fence).is_none(), "{not_fence:?}");
        }
        let open = Fence::opening("````").expect("a fence");
        for closing in ["````", "`````", "   ````  "] {
            assert!(open.closed_by(closing), "{closing:?}");
        }
        for not_closing in ["```", "~~~~", "```` text", "    ````"] {
            assert!(!open.closed_by(not_closing), "{not_closing:?}");
        }
    }

    /// Where a fence ends and a link line goes on.
    #[test]
    fn fences_and_link_lines_end_where_commonmark_ends_them() {
        let cases: [(&str, &[&str]); 9] = [
            ("```\n~~~\n[x](a.md)\n```\n", &[]),
            ("````\n```\n[x](a.md)\n````\n[y](b.md)\n", &["b.md"]),
            ("    ```\n[x](a.md)\n", &["a.md"]),
            (
                "```\ncode\n``` text\n[b](gone.md)\n```\n[c](c.md)\n",
                &["c.md"],
            ),
            ("```a``` b\n[x](gone.md)\n", &["gone.md"]),
            ("~~~ a`b\n[x](a.md)\n~~~\n", &[]),
            ("[i](#top) [j](gone.md)\n", &["gone.md"]),
            ("[f](mailto:a@b.c) [j](gone.md)\n", &["gone.md"]),
            ("[x](a.md \"t](b.md)\") [y](c.md)\n", &["a.md", "c.md"]),
        ];
        for (body, expected) in cases {
            assert_eq!(link_targets(body), expected, "{body:?}");
        }
    }

    #[test]
    fn a_code_span_closes_on_a_run_of_its_own_length() {
        let cases = [
            ("a `b` c", "a   c"),
            ("`a ``b` c", "  c"),
            ("`a b``c` d", "  d"),
            ("``a ` b`` c", "  c"),
            ("a `b", "a `b"),
            ("a ``b` c", "a ``b` c"),
            ("no span", "no span"),
            ("`a` and `b`", "  and  "),
        ];
        for (line, expected) in cases {
            assert_eq!(without_code_spans(line), expected, "{line:?}");
        }
    }

    #[test]
    fn a_link_destination_ends_where_commonmark_ends_it() {
        let cases = [
            ("<a b.md>) tail", ("a b.md", " tail")),
            ("<a.md>", ("a.md", "")),
            ("<a.md) [b](c.md)", ("", "a.md) [b](c.md)")),
            ("<a.md> tail", ("a.md", "")),
            (" <a b.md>) tail", ("a b.md", " tail")),
            ("  a.md) tail", ("a.md", " tail")),
            ("a.md) b) c", ("a.md", " b) c")),
            ("f(1).md) tail", ("f(1).md", " tail")),
            ("a.md \"Title\") tail", ("a.md", " tail")),
            ("a.md \"(\") [b](c.md)", ("a.md", " [b](c.md)")),
            ("a.md 'x)') tail", ("a.md", " tail")),
            ("a.md (t)) tail", ("a.md", " tail")),
            ("a.md", ("a.md", "")),
            ("", ("", "")),
            (")", ("", "")),
        ];
        for (rest, expected) in cases {
            assert_eq!(link_destination(rest), expected, "{rest:?}");
        }
    }

    #[test]
    fn only_a_two_digit_hex_escape_is_decoded() {
        let cases = [
            ("my%20file.md", "my file.md".to_string()),
            ("%2e%2E/x", "../x".to_string()),
            ("%+f.md", "%+f.md".to_string()),
            ("%2", "%2".to_string()),
            ("%zz%41", "%zzA".to_string()),
            ("%ff.md", "%ff.md".to_string()),
        ];
        for (path, decoded) in cases {
            assert_eq!(percent_decoded(path), decoded, "{path}");
        }
    }
    #[test]
    fn a_scheme_is_letters_then_letters_digits_plus_minus_and_dot() {
        for scheme in [
            "https://x",
            "c++:x",
            "a.b:",
            "a-b:c",
            "A1:x",
            "mailto:a",
            "abcdefghijklmnopqrstuvwxyzabcdef:x",
        ] {
            assert!(has_scheme(scheme), "{scheme}");
        }
        for not_scheme in [
            "1a:",
            ":x",
            "a b:c",
            "a_b:c",
            "file.md",
            "a/b:c",
            "é:x",
            "C:\\x",
            "c:x",
            "abcdefghijklmnopqrstuvwxyzabcdefg:x",
        ] {
            assert!(!has_scheme(not_scheme), "{not_scheme}");
        }
    }
}
