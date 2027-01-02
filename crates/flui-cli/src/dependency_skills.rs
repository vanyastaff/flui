//! The agent skills an application's FLUI dependencies ship, copied where its agent reads them.
//!
//! A FLUI package ships its skills as `skills/<skill>/SKILL.md` beside its manifest
//! (`flui-material`, `flui-cupertino`); an agent working on the application reads only the
//! application's own directories. `flui skills sync` copies each shipped skill into
//! `.agents/skills/<dir>` at the workspace root, and `flui analyze` reports a copy that no
//! longer matches the package the application resolves to, or whose package it no longer
//! depends on.
//!
//! A FLUI package is a dependency (not a workspace member) named `flui` or `flui-…`, or one that
//! depends on `flui` or `flui-sdk` directly. Its skill keeps its directory name when that name
//! is the package's or starts with it (`flui-material`); otherwise the copy is
//! `<package>-<skill>`, and the copied front matter's `name` says the same, as the format holds
//! a skill's `name` to its directory.
//!
//! A copy is a directory, not a link: a link into cargo's registry names the version in its path
//! and needs a privilege on Windows. Each copy holds [`MARKER`], which names the package and the
//! version it came from; a directory without one is the application's own and is never
//! replaced or removed. [`Copy::of`] is the one place that says what a copy holds: the sync
//! writes it, and the check compares the directory with it byte for byte, so a path
//! dependency whose skill changed under the same version is caught too.
//!
//! A package's files are input this tool does not control: a skill holding more than
//! [`MAX_FILES`] files or [`MAX_BYTES`] bytes is refused before anything is copied, and a link
//! inside it is not followed (a packaged crate holds none).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use cargo_metadata::{Metadata, Package};

use crate::skills::Finding;

/// Where the copies go, under the workspace root: the location the Agent Skills format shares
/// between agents.
pub(crate) const SYNC_DIR: &str = ".agents/skills";

/// The file that marks a directory under [`SYNC_DIR`] as a copy, and says of what.
pub(crate) const MARKER: &str = ".flui-dependency";

/// The most files one shipped skill may hold.
const MAX_FILES: usize = 256;

/// The most bytes one shipped skill may hold.
const MAX_BYTES: u64 = 4 * 1024 * 1024;

/// The packages whose direct dependents are FLUI packages.
const FLUI_ROOTS: [&str; 2] = ["flui", "flui-sdk"];

/// One skill a FLUI dependency ships.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DependencySkill {
    /// The package's name.
    pub(crate) package: String,
    /// The version the application resolves it to.
    pub(crate) version: String,
    /// The skill's directory in the package.
    pub(crate) source: PathBuf,
    /// The directory the copy takes under [`SYNC_DIR`].
    pub(crate) dir: String,
}

impl DependencySkill {
    /// What [`MARKER`] holds for this skill.
    fn marker(&self) -> String {
        format!("{} {}\n", self.package, self.version)
    }
}

impl fmt::Display for DependencySkill {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {} ({})", self.package, self.version, self.dir)
    }
}

/// The skills the FLUI dependencies in `metadata` ship, by directory under [`SYNC_DIR`]. Two
/// skills that would take one directory keep the first, by package and skill name, and the
/// second is a finding.
pub(crate) fn dependency_skills(metadata: &Metadata) -> (Vec<DependencySkill>, Vec<Finding>) {
    let members: BTreeSet<_> = metadata.workspace_members.iter().collect();
    let mut packages: Vec<&Package> = metadata
        .packages
        .iter()
        .filter(|package| !members.contains(&package.id) && is_flui_package(package))
        .collect();
    packages.sort_by(|a, b| (a.name.as_str(), &a.version).cmp(&(b.name.as_str(), &b.version)));
    let mut by_dir: BTreeMap<String, DependencySkill> = BTreeMap::new();
    let mut findings = Vec::new();
    for package in packages {
        let Some(root) = package.manifest_path.parent() else {
            continue;
        };
        for source in skill_dirs(&root.as_std_path().join("skills")) {
            let Some(skill) = source.file_name().and_then(|name| name.to_str()) else {
                continue;
            };
            let name = package.name.as_str();
            let dir = if skill == name || skill.starts_with(&format!("{name}-")) {
                skill.to_owned()
            } else {
                format!("{name}-{skill}")
            };
            let dependency_skill = DependencySkill {
                package: name.to_owned(),
                version: package.version.to_string(),
                source: source.clone(),
                dir: dir.clone(),
            };
            if let Some(first) = by_dir.get(&dir) {
                findings.push(Finding {
                    path: source,
                    message: format!("would be copied to `{dir}`, which {first} already takes"),
                });
            } else {
                by_dir.insert(dir, dependency_skill);
            }
        }
    }
    (by_dir.into_values().collect(), findings)
}

/// Whether `package` is a FLUI package: named `flui` or `flui-…`, or depending on one of
/// [`FLUI_ROOTS`] directly.
fn is_flui_package(package: &Package) -> bool {
    let name = package.name.as_str();
    name == "flui"
        || name.starts_with("flui-")
        || package
            .dependencies
            .iter()
            .any(|dependency| FLUI_ROOTS.contains(&dependency.name.as_str()))
}

/// The directories under `skills` that hold a `SKILL.md`, in name order; none when `skills`
/// does not exist.
fn skill_dirs(skills: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(skills) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|dir| dir.join("SKILL.md").is_file())
        .collect();
    dirs.sort();
    dirs
}

/// What the copy of one shipped skill holds: each file by its path inside the directory,
/// [`MARKER`] included.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Copy {
    files: BTreeMap<PathBuf, Vec<u8>>,
}

impl Copy {
    /// The copy of `skill`: its files, its `SKILL.md` named after the copy's directory, and the
    /// marker.
    ///
    /// # Errors
    ///
    /// A file cannot be read, or the skill holds more than [`MAX_FILES`] files or
    /// [`MAX_BYTES`] bytes; the message starts lowercase.
    pub(crate) fn of(skill: &DependencySkill) -> Result<Self, String> {
        let mut files = BTreeMap::new();
        let mut bytes = 0;
        read_tree(&skill.source, Path::new(""), &mut files, &mut bytes)?;
        let keeps_its_name = skill
            .source
            .file_name()
            .is_some_and(|name| name == skill.dir.as_str());
        if !keeps_its_name {
            let file = PathBuf::from("SKILL.md");
            let text = files
                .get(&file)
                .and_then(|text| std::str::from_utf8(text).ok())
                .ok_or("holds a SKILL.md that is not UTF-8")?;
            let renamed = named(text, &skill.dir).into_bytes();
            files.insert(file, renamed);
        }
        files.insert(PathBuf::from(MARKER), skill.marker().into_bytes());
        Ok(Self { files })
    }

    /// What the directory `dir` holds, read as [`Copy::of`] reads a skill, with the same
    /// bounds; `None` when it does not exist.
    ///
    /// # Errors
    ///
    /// As [`Copy::of`].
    fn read(dir: &Path) -> Result<Option<Self>, String> {
        if !dir.is_dir() {
            return Ok(None);
        }
        let mut files = BTreeMap::new();
        let mut bytes = 0;
        read_tree(dir, Path::new(""), &mut files, &mut bytes)?;
        Ok(Some(Self { files }))
    }

    /// Writes the copy to `dir`, which holds nothing of the application's: what was there goes.
    fn write(&self, dir: &Path) -> std::io::Result<()> {
        if dir.exists() {
            fs::remove_dir_all(dir)?;
        }
        for (path, bytes) in &self.files {
            let file = dir.join(path);
            if let Some(parent) = file.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(file, bytes)?;
        }
        Ok(())
    }
}

/// Every regular file under `dir`, by its path below `base`, counted against the bounds. A
/// link is not followed.
fn read_tree(
    dir: &Path,
    base: &Path,
    files: &mut BTreeMap<PathBuf, Vec<u8>>,
    bytes: &mut u64,
) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|error| format!("cannot be read: {error}"))?;
    for entry in entries {
        let entry =
            entry.map_err(|error| format!("holds an entry that cannot be read: {error}"))?;
        let kind = entry
            .file_type()
            .map_err(|error| format!("holds an entry that cannot be read: {error}"))?;
        let path = base.join(entry.file_name());
        if kind.is_dir() {
            read_tree(&entry.path(), &path, files, bytes)?;
        } else if kind.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| format!("holds a file that cannot be read: {error}"))?
                .len();
            *bytes = bytes.saturating_add(size);
            if files.len() >= MAX_FILES || *bytes > MAX_BYTES {
                return Err(format!(
                    "holds more than {MAX_FILES} files or {MAX_BYTES} bytes"
                ));
            }
            let content = fs::read(entry.path())
                .map_err(|error| format!("holds a file that cannot be read: {error}"))?;
            files.insert(path, content);
        }
    }
    Ok(())
}

/// `text` with the front matter's `name` set to `dir`; unchanged when it has no front matter or
/// no `name` line, which the skill lint then reports.
fn named(text: &str, dir: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut fences = 0;
    for line in text.split_inclusive('\n') {
        let bare = line.trim_end_matches(['\n', '\r']);
        if bare == "---" {
            fences += 1;
        }
        if fences == 1 && bare.starts_with("name:") {
            let ending = &line[bare.len()..];
            out.push_str("name: ");
            out.push_str(dir);
            out.push_str(ending);
        } else {
            out.push_str(line);
        }
    }
    out
}

/// What one sync did.
#[derive(Debug, Default)]
pub(crate) struct Sync {
    /// The skills copied, or copied again because they differed.
    pub(crate) copied: Vec<DependencySkill>,
    /// The skills whose copy already matched.
    pub(crate) unchanged: usize,
    /// The copies removed because no FLUI dependency ships them any more.
    pub(crate) removed: Vec<PathBuf>,
    /// What was not done: a skill that could not be read or written, a directory the
    /// application's own skill already takes.
    pub(crate) refused: Vec<Finding>,
}

/// Copies every skill in `dependency_skills` into `root`'s [`SYNC_DIR`] and removes the copies no
/// skill in it names.
pub(crate) fn sync(root: &Path, dependency_skills: &[DependencySkill]) -> Sync {
    let target = root.join(SYNC_DIR);
    let mut done = Sync::default();
    let wanted: BTreeSet<&str> = dependency_skills
        .iter()
        .map(|skill| skill.dir.as_str())
        .collect();
    for dir in copies(&target) {
        let name = dir.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if wanted.contains(name) {
            continue;
        }
        match fs::remove_dir_all(&dir) {
            Ok(()) => done.removed.push(dir),
            Err(error) => done.refused.push(Finding {
                path: dir,
                message: format!("could not be removed: {error}"),
            }),
        }
    }
    for skill in dependency_skills {
        let dir = target.join(&skill.dir);
        if dir.exists() && !dir.join(MARKER).is_file() {
            done.refused.push(Finding {
                path: dir,
                message: format!("is the application's own skill, so {skill} is not copied"),
            });
            continue;
        }
        let copy = match Copy::of(skill) {
            Ok(copy) => copy,
            Err(message) => {
                done.refused.push(Finding {
                    path: skill.source.clone(),
                    message,
                });
                continue;
            }
        };
        if Copy::read(&dir).ok().flatten().as_ref() == Some(&copy) {
            done.unchanged += 1;
            continue;
        }
        match copy.write(&dir) {
            Ok(()) => done.copied.push(skill.clone()),
            Err(error) => done.refused.push(Finding {
                path: dir,
                message: format!("could not be written: {error}"),
            }),
        }
    }
    done
}

/// What `flui analyze` found of the copies under `root`.
#[derive(Debug, Default)]
pub(crate) struct Check {
    /// Copies that differ from what the application resolves, or whose package it no longer
    /// depends on.
    pub(crate) findings: Vec<Finding>,
    /// Shipped skills with no copy yet.
    pub(crate) missing: Vec<DependencySkill>,
}

/// Compares the copies in `root`'s [`SYNC_DIR`] with `dependency_skills`.
pub(crate) fn check(root: &Path, dependency_skills: &[DependencySkill]) -> Check {
    let target = root.join(SYNC_DIR);
    let mut found = Check::default();
    let wanted: BTreeSet<&str> = dependency_skills
        .iter()
        .map(|skill| skill.dir.as_str())
        .collect();
    for dir in copies(&target) {
        let name = dir.file_name().and_then(|name| name.to_str()).unwrap_or("");
        if !wanted.contains(name) {
            let from = fs::read_to_string(dir.join(MARKER)).unwrap_or_default();
            found.findings.push(Finding {
                path: dir,
                message: format!(
                    "was copied from {}, which the application no longer depends on: run \
                     `flui skills sync`",
                    from.trim()
                ),
            });
        }
    }
    for skill in dependency_skills {
        let dir = target.join(&skill.dir);
        if !dir.join(MARKER).is_file() {
            if !dir.exists() {
                found.missing.push(skill.clone());
            }
            continue;
        }
        let differs = match (Copy::of(skill), Copy::read(&dir)) {
            (Ok(copy), Ok(Some(on_disk))) => copy != on_disk,
            (Err(message), _) => {
                found.findings.push(Finding {
                    path: skill.source.clone(),
                    message,
                });
                continue;
            }
            (Ok(_), Ok(None)) => true,
            (Ok(_), Err(message)) => {
                found.findings.push(Finding { path: dir, message });
                continue;
            }
        };
        if differs {
            let from = fs::read_to_string(dir.join(MARKER)).unwrap_or_default();
            found.findings.push(Finding {
                path: dir,
                message: format!(
                    "was copied from {} and differs from {} {}, which the application now \
                     resolves: run `flui skills sync`",
                    from.trim(),
                    skill.package,
                    skill.version
                ),
            });
        }
    }
    found
}

/// The directories under `target` that hold [`MARKER`], in name order.
fn copies(target: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(target) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|dir| dir.join(MARKER).is_file())
        .collect();
    dirs.sort();
    dirs
}

/// The dependency graph of the workspace at `root`, as `cargo metadata` resolves it.
///
/// # Errors
///
/// `cargo metadata` failed.
pub(crate) fn metadata(root: &Path) -> Result<Metadata, cargo_metadata::Error> {
    cargo_metadata::MetadataCommand::new()
        .current_dir(root)
        .exec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_names_its_directory_in_the_front_matter_only() {
        let text = "---\nname: guide\ndescription: d\n---\nname: kept in the body\n";
        assert_eq!(
            named(text, "flui-demo-guide"),
            "---\nname: flui-demo-guide\ndescription: d\n---\nname: kept in the body\n"
        );
        let crlf = "---\r\nname: guide\r\n---\r\n";
        assert_eq!(named(crlf, "x"), "---\r\nname: x\r\n---\r\n");
        assert_eq!(named("no front matter\n", "x"), "no front matter\n");
    }

    #[test]
    fn a_skill_past_its_bounds_is_refused_before_it_is_copied() {
        let root = tempfile::TempDir::new().expect("temp dir");
        let source = root.path().join("big");
        fs::create_dir_all(&source).expect("a skill directory");
        fs::write(source.join("SKILL.md"), "---\nname: big\n---\n").expect("a SKILL.md");
        for file in 0..MAX_FILES {
            fs::write(source.join(format!("{file}.md")), "x").expect("a file");
        }
        let skill = DependencySkill {
            package: "flui-big".to_owned(),
            version: "0.1.0".to_owned(),
            source,
            dir: "flui-big-big".to_owned(),
        };
        let refused = Copy::of(&skill).expect_err("a skill past the file bound");
        assert!(refused.contains("more than 256 files"), "{refused}");
        let done = sync(root.path(), std::slice::from_ref(&skill));
        assert!(done.copied.is_empty(), "{:?}", done.copied);
        assert_eq!(done.refused.len(), 1);
        assert!(!root.path().join(SYNC_DIR).join("flui-big-big").exists());
    }
}
