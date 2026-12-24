//! What a `cargo test` was built of, which rustc writes down beside each thing it builds.

use std::path::{Path, PathBuf};

use cargo_metadata::Artifact;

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
    files: Vec<PathBuf>,
}

impl Artifacts {
    pub(super) fn add(&mut self, artifact: &Artifact) {
        let Some(package) = artifact.manifest_path.parent() else {
            return;
        };
        let files = artifact.filenames.iter().chain(&artifact.executable);
        self.artifacts.push(Written {
            package: package.as_std_path().to_owned(),
            files: files.map(|file| file.as_std_path().to_owned()).collect(),
        });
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
