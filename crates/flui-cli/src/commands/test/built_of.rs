//! What a `cargo test` was built of, which rustc writes down beside each thing it builds.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use cargo_metadata::Artifact;

use super::programs::is_library;
use crate::dep_info;
use crate::watch::canonical_or_given;

/// What a `cargo test` built.
#[derive(Debug, Default)]
pub(super) struct Artifacts {
    artifacts: Vec<Written>,
}

/// What cargo wrote for a target.
#[derive(Debug)]
struct Written {
    /// The root of its package.
    package: PathBuf,
    /// The first source of a library or a program, which is of the app and not of its tests.
    app: Option<PathBuf>,
    files: Vec<PathBuf>,
}

impl Artifacts {
    pub(super) fn add(&mut self, artifact: &Artifact) {
        let Some(package) = artifact.manifest_path.parent() else {
            return;
        };
        let files = artifact.filenames.iter().chain(&artifact.executable);
        let target = &artifact.target;
        // A procedural macro runs in the compiler: what the tests expand is not known.
        let is_the_apps = target.is_bin() || (is_library(target) && !target.is_proc_macro());
        self.artifacts.push(Written {
            package: package.as_std_path().to_owned(),
            app: is_the_apps.then(|| target.src_path.as_std_path().to_owned()),
            files: files.map(|file| file.as_std_path().to_owned()).collect(),
        });
    }

    /// The sources of the libraries and the programs of the packages at `packages`, members of
    /// `workspace`, canonical, and whether each is the first of one.
    pub(super) fn sources_of_the_app(
        &self,
        packages: &BTreeSet<&Path>,
        workspace: &Path,
    ) -> BTreeMap<PathBuf, bool> {
        let mut sources = BTreeMap::new();
        for (of, first) in self.of_the_app(packages) {
            for info in of.files.iter().flat_map(|written| beside(written)) {
                for source in dep_info::read_by_build(&info, workspace) {
                    sources.entry(source).or_insert(false);
                }
            }
            // Cargo leaves nothing beside a program it builds for the tests to start.
            sources.insert(canonical_or_given(first), true);
        }
        sources
    }

    /// The libraries of the packages at `packages`, as other crates are linked with them.
    pub(super) fn libraries_of_the_app(
        &self,
        packages: &BTreeSet<&Path>,
    ) -> impl Iterator<Item = &Path> {
        let files = self.of_the_app(packages).flat_map(|(of, _)| &of.files);
        let files = files.map(PathBuf::as_path);
        files.filter(|file| file.extension().is_some_and(|of| of == "rlib"))
    }

    /// The libraries and the programs of the packages at `packages`, each with its first source.
    fn of_the_app(&self, packages: &BTreeSet<&Path>) -> impl Iterator<Item = (&Written, &Path)> {
        let artifacts = self.artifacts.iter();
        let artifacts = artifacts.filter(|of| packages.contains(&*of.package));
        artifacts.filter_map(|of| Some((of, of.app.as_deref()?)))
    }

    /// Whether one of them was built of `file`, a canonical path. Rustc names the files of a package
    /// from the root of the `workspace`, or from the package's own if it is no member.
    pub(super) fn are_built_of(&self, file: &Path, workspace: &Path) -> bool {
        self.artifacts
            .iter()
            .filter(|of| file.starts_with(canonical_or_given(&of.package)))
            .any(|of| {
                let is_file = |named: PathBuf| {
                    named.file_name() == file.file_name()
                        && [workspace, &of.package]
                            .iter()
                            .any(|root| canonical_or_given(&root.join(&named)) == file)
                };
                of.files
                    .iter()
                    .flat_map(|written| beside(written))
                    .filter_map(|info| std::fs::read_to_string(info).ok())
                    .any(|info| dep_info::paths(&info).any(is_file))
            })
    }
}

/// Where the `.d` file of `artifact` may be: a library's file has `lib` in front of its name.
fn beside(artifact: &Path) -> Vec<PathBuf> {
    let stem = artifact.file_stem().unwrap_or_default().to_string_lossy();
    let of = |name: &str| artifact.with_file_name(format!("{name}.d"));
    let library = stem.strip_prefix("lib").map(of);
    library.into_iter().chain([of(&stem)]).collect()
}
