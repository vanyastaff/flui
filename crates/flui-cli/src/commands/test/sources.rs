//! The files a watch looks at: those of the project's packages and of every package on this machine
//! they are built of.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fs::Metadata;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, SystemTime};

use cargo_metadata::{MetadataCommand, PackageId};

use crate::build::toolchain::cargo::metadata_failed;
use crate::error::{CliError, CliResult};
use crate::watch::{SourceWatcher, canonical_or_given};

/// The names of files that change what cargo builds wherever they are, besides Rust's sources.
const BUILD_FILES: [&str; 4] = [
    "Cargo.toml",
    "Cargo.lock",
    "rust-toolchain",
    "rust-toolchain.toml",
];

/// The largest file whose content is read to tell whether a save changed it. Of a larger one the
/// size and the time say so.
const READ_WHOLE: u64 = 16 << 20;

/// What was saved, by the name a person knows each file by.
#[derive(Debug, Default)]
pub(super) struct Change {
    pub(super) files: BTreeMap<PathBuf, Saved>,
}

/// A file that was saved, or deleted.
#[derive(Debug, Clone)]
pub(super) struct Saved {
    /// The file as the system names it.
    pub(super) path: PathBuf,
    /// The package it is in. None for what tells cargo how to build, which is no package's.
    pub(super) package: Option<String>,
    /// Cargo builds of it: it is a Rust source, or tells cargo how to build. Of any other file the
    /// tests may read while they run.
    pub(super) is_built: bool,
    /// It was not there before.
    pub(super) is_new: bool,
    /// When it was written; none of one that is gone.
    pub(super) written: Option<SystemTime>,
    /// The project may have other packages or targets for it.
    pub(super) is_of_the_project: bool,
}

impl Change {
    pub(super) fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether the project may have other packages or targets now.
    pub(super) fn is_of_the_project(&self) -> bool {
        self.files.values().any(|saved| saved.is_of_the_project)
    }
}

/// A package whose files are watched.
#[derive(Debug)]
struct Package {
    name: String,
    root: PathBuf,
}

/// The watched files.
#[derive(Debug)]
pub(super) struct Sources {
    watcher: SourceWatcher,
    /// Where cargo runs, which files are named from.
    directory: PathBuf,
    packages: Vec<Package>,
    /// Directories cargo writes to.
    written_by_cargo: Vec<PathBuf>,
    /// The directories watched with all that is below them.
    whole: BTreeSet<PathBuf>,
    /// The roots of packages and the directories that hold one, watched without what is below them.
    shallow: BTreeSet<PathBuf>,
    /// The files that were seen to be there.
    known: BTreeSet<PathBuf>,
    /// What each file that changed held then; nothing of one that was gone.
    held: BTreeMap<PathBuf, Option<u64>>,
    /// When the last changes were looked at.
    looked: SystemTime,
}

impl Sources {
    /// The files the packages cargo takes in `directory` are built of.
    ///
    /// # Errors
    ///
    /// The failure of `cargo metadata`, or of the system to watch a directory.
    pub(super) fn of(directory: &Path) -> CliResult<Self> {
        let mut sources = Self {
            watcher: SourceWatcher::try_new().map_err(not_watched)?,
            directory: canonical_or_given(directory),
            packages: Vec::new(),
            written_by_cargo: Vec::new(),
            whole: BTreeSet::new(),
            shallow: BTreeSet::new(),
            known: BTreeSet::new(),
            held: BTreeMap::new(),
            looked: SystemTime::now(),
        };
        sources.read_again()?;
        Ok(sources)
    }

    /// Takes up the packages there are now. What was saved meanwhile is still told: nothing that is
    /// watched is let go.
    ///
    /// # Errors
    ///
    /// The failure of `cargo metadata`, or of the system to watch a directory.
    pub(super) fn read_again(&mut self) -> CliResult<()> {
        let metadata = MetadataCommand::new()
            .current_dir(&self.directory)
            .exec()
            .map_err(metadata_failed)?;
        let build = metadata.build_directory.as_ref();
        self.written_by_cargo = [Some(&metadata.target_directory), build]
            .into_iter()
            .flatten()
            .map(|of| canonical_or_given(of.as_std_path()))
            .collect();
        self.packages = local_packages(&metadata)
            .into_iter()
            .map(|id| &metadata[id])
            .filter_map(|package| {
                Some(Package {
                    name: package.name.to_string(),
                    root: canonical_or_given(package.manifest_path.parent()?.as_std_path()),
                })
            })
            .collect();
        let workspace = canonical_or_given(metadata.workspace_root.as_std_path());
        self.watch(&workspace)?;
        // Cargo writes it when it is asked for the packages, as here.
        let lock = workspace.join("Cargo.lock");
        self.held.insert(lock.clone(), held_by(&lock));
        Ok(())
    }

    /// How many packages are watched.
    pub(super) fn packages(&self) -> usize {
        self.packages.len()
    }

    /// Watches the packages, and what tells cargo how to build at `workspace`, the root above them.
    fn watch(&mut self, workspace: &Path) -> CliResult<()> {
        let (whole, shallow) = (self.whole.clone(), self.shallow.clone());
        let roots: Vec<PathBuf> = self.packages.iter().map(|of| of.root.clone()).collect();
        for root in &roots {
            self.watch_shallow(root)?;
        }
        // What was watched before tells of its new files itself.
        for directory in self.whole.difference(&whole) {
            self.known.extend(files_below(directory));
        }
        for directory in self.shallow.difference(&shallow) {
            self.known.extend(files_in(directory));
        }
        if !roots.iter().any(|root| root == workspace) {
            let configuration = workspace.join(".cargo").join("config.toml");
            let files = BUILD_FILES.map(|name| workspace.join(name)).into_iter();
            for file in files.chain([configuration]).filter(|file| file.is_file()) {
                if self.known.insert(file.clone()) {
                    self.watcher.watch(&file, false).map_err(not_watched)?;
                }
            }
        }
        Ok(())
    }

    /// Watches `directory`, the root of a package or one that holds some, and each directory in it.
    fn watch_shallow(&mut self, directory: &Path) -> CliResult<()> {
        if !self.shallow.contains(directory) {
            if !self.watch_directory(directory, false)? {
                return Ok(());
            }
            self.shallow.insert(directory.to_owned());
        }
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            self.watch_whole(&entry.path())?;
        }
        Ok(())
    }

    /// Watches the directory `path` of a package with what is below it, unless the package's tests are
    /// not written there. A package in it is watched as one, where the tests need it.
    fn watch_whole(&mut self, path: &Path) -> CliResult<()> {
        let is_a_package = || path.join("Cargo.toml").is_file();
        if !path.is_dir() || self.whole.contains(path) || self.is_left_out(path) || is_a_package() {
            return Ok(());
        }
        if self.packages.iter().any(|of| of.root.starts_with(path)) {
            return self.watch_shallow(path);
        }
        if self.watch_directory(path, true)? {
            self.whole.insert(path.to_owned());
        }
        Ok(())
    }

    /// Whether the directory `path` is watched from here on; one that is gone meanwhile is not.
    fn watch_directory(&mut self, path: &Path, is_whole: bool) -> CliResult<bool> {
        match self.watcher.watch(path, is_whole) {
            Ok(()) => Ok(true),
            Err(_) if !path.exists() => Ok(false),
            Err(error) => Err(not_watched(error)),
        }
    }

    /// What was saved within `wait`, or before it; `None` when nothing was.
    ///
    /// # Errors
    ///
    /// When the files are watched no more.
    pub(super) fn changed(&mut self, wait: Duration) -> CliResult<Option<Change>> {
        let paths = match self.watcher.recv_timeout(wait) {
            Ok(paths) => paths,
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            Err(RecvTimeoutError::Disconnected) => {
                return Err(not_watched("the watcher ended"));
            }
        };
        for lost in self.watcher.take_lost() {
            self.whole.remove(&lost);
            self.shallow.remove(&lost);
        }
        let looked = std::mem::replace(&mut self.looked, SystemTime::now());
        let mut change = Change::default();
        let mut paths = VecDeque::from(paths);
        while let Some(path) = paths.pop_front() {
            let canonical = canonical_or_given(&path);
            // A file that a package links from elsewhere is the package's by the link's name.
            let is_linked =
                self.package_of(&canonical).is_none() && self.package_of(&path).is_some();
            let path = if is_linked { path } else { canonical };
            if path.is_dir() {
                paths.extend(self.files_since(&path, looked)?);
                continue;
            }
            if !path.exists() {
                // Of a directory that is gone, the files that were below it are.
                let below = self.known.range(path.clone()..);
                let below = below.take_while(|file| file.starts_with(&path));
                paths.extend(below.filter(|file| **file != path).cloned());
            }
            self.add(&path, &mut change);
        }
        Ok((!change.is_empty()).then_some(change))
    }

    /// The files of `directory` that are new or were written since `looked`. The system names a
    /// directory when it is made or moved there, and when it lost what changed below it.
    fn files_since(&mut self, directory: &Path, looked: SystemTime) -> CliResult<Vec<PathBuf>> {
        if self.is_left_out(directory) {
            return Ok(Vec::new());
        }
        if directory
            .parent()
            .is_some_and(|parent| self.shallow.contains(parent))
        {
            self.watch_whole(directory)?;
        }
        let mut files = if self.shallow.contains(directory) {
            files_in(directory)
        } else if directory
            .ancestors()
            .any(|above| self.whole.contains(above))
        {
            files_below(directory)
        } else {
            Vec::new()
        };
        files.retain(|file| {
            let is_since = || written_at(file).is_some_and(|written| written >= looked);
            !self.known.contains(file) || is_since()
        });
        Ok(files)
    }

    /// The package `path` is in, by the root nearest to it.
    fn package_of(&self, path: &Path) -> Option<&Package> {
        self.packages
            .iter()
            .filter(|of| path.starts_with(&of.root))
            .max_by_key(|of| of.root.as_os_str().len())
    }

    /// Adds the file `path` to `change`, unless it is none of the tests' or holds what it held.
    fn add(&mut self, path: &Path, change: &mut Change) {
        if self.is_left_out(path) {
            return;
        }
        let holds = held_by(path);
        let was_there = if holds.is_some() {
            !self.known.insert(path.to_owned())
        } else {
            self.known.remove(path)
        };
        // An editor's probe of a directory is written and gone before it is looked at.
        if holds.is_none() && !was_there {
            return;
        }
        // Cargo and an editor that formats write a file as it was.
        if self.held.insert(path.to_owned(), holds) == Some(holds) {
            return;
        }
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_rust = path.extension().is_some_and(|of| of == "rs");
        let directory = path.parent();
        let is_configuration = directory.is_some_and(|directory| directory.ends_with(".cargo"));
        let is_built = is_rust || is_configuration || BUILD_FILES.contains(&name.as_ref());
        let owner = self.package_of(path).map(|of| of.name.clone());
        if !is_built && owner.is_none() {
            return;
        }
        let is_new = holds.is_some() && !was_there;
        let saved = Saved {
            path: path.to_owned(),
            package: owner.filter(|_| is_rust || !is_built),
            is_built,
            is_new,
            written: written_at(path),
            // Cargo finds targets by their files.
            is_of_the_project: name == "Cargo.toml" || is_rust && (is_new || holds.is_none()),
        };
        let named = path.strip_prefix(&self.directory).unwrap_or(path);
        change.files.insert(named.to_owned(), saved);
    }

    /// Whether `path` is one nobody writes tests in: what cargo makes, a hidden file, or what an
    /// editor keeps beside the file it edits.
    fn is_left_out(&self, path: &Path) -> bool {
        if self.written_by_cargo.iter().any(|of| path.starts_with(of)) {
            return true;
        }
        let root = self.package_of(path).map(|of| of.root.as_path());
        let inside = root.and_then(|root| path.strip_prefix(root).ok());
        let is_hidden = inside.is_some_and(|inside| {
            inside.iter().any(|part| {
                let part = part.to_string_lossy();
                part.starts_with('.') && part != ".cargo"
            })
        });
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        is_hidden || name.ends_with('~') || name.ends_with('#')
    }
}

/// The packages on this machine that the packages cargo takes are built of, those included.
fn local_packages(metadata: &cargo_metadata::Metadata) -> BTreeSet<&PackageId> {
    let mut taken = BTreeSet::new();
    let mut found: Vec<&PackageId> = metadata
        .workspace_default_packages()
        .into_iter()
        .map(|package| &package.id)
        .collect();
    while let Some(id) = found.pop() {
        // A package of a registry or of git does not change under a build.
        if metadata[id].source.is_some() || !taken.insert(id) {
            continue;
        }
        let nodes = metadata.resolve.iter().flat_map(|resolve| &resolve.nodes);
        let of = nodes.filter(|node| node.id == *id);
        found.extend(of.flat_map(|node| &node.dependencies));
    }
    taken
}

/// Every file below `directory`, by its links too, as the watcher follows them.
fn files_below(directory: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut seen = BTreeSet::new();
    let mut directories = vec![directory.to_owned()];
    while let Some(directory) = directories.pop() {
        // A link may lead back to where it is.
        if !seen.insert(canonical_or_given(&directory)) {
            continue;
        }
        for entry in std::fs::read_dir(directory).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                directories.push(path);
            } else {
                files.push(path);
            }
        }
    }
    files
}

/// The files of `directory` itself.
fn files_in(directory: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    entries
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .collect()
}

fn written_at(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).ok()?.modified().ok()
}

/// What tells two contents of the file `path` apart; `None` of one that is not there, and of what is
/// no file: a pipe holds up whoever reads it.
fn held_by(path: &Path) -> Option<u64> {
    let metadata = std::fs::metadata(path).ok().filter(Metadata::is_file)?;
    let mut hasher = DefaultHasher::new();
    if metadata.len() <= READ_WHOLE {
        std::fs::read(path).ok()?.hash(&mut hasher);
    } else {
        (metadata.len(), metadata.modified().ok()).hash(&mut hasher);
    }
    Some(hasher.finish())
}

fn not_watched(why: impl std::fmt::Display) -> CliError {
    CliError::command_failed(format!("the sources are not watched: {why}"), None)
}
