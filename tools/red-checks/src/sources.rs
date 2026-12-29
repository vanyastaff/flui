//! The packages of a checkout and the breaks their tests name.

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use crate::scan::{Break, Site, in_words};

/// The Rust files of one package, as they are in the working tree.
#[derive(Debug)]
pub struct Sources {
    /// The package's directory, from the root of the checkout.
    pub package: PathBuf,
    /// Each file from the package's directory, with its text.
    files: Vec<(PathBuf, String)>,
}

impl Sources {
    /// The packages of the checkout at `root` whose tracked files name a break, in words too.
    ///
    /// # Errors
    ///
    /// Git does not list the files, or one cannot be read.
    pub fn of_checkout(root: &Path) -> Result<Vec<Self>> {
        let listed = Command::new("git")
            .current_dir(root)
            .args(["ls-files", "-z", "--", "*.rs", "*Cargo.toml"])
            .output()
            .context("git lists the sources")?;
        ensure!(
            listed.status.success(),
            "git ls-files: {}",
            String::from_utf8_lossy(&listed.stderr)
        );
        let listed = String::from_utf8(listed.stdout).context("a path that is not UTF-8")?;
        let (manifests, sources): (Vec<&Path>, Vec<&Path>) = listed
            .split_terminator('\0')
            .map(Path::new)
            .partition(|path| path.ends_with("Cargo.toml"));
        let mut packages: Vec<Self> = manifests
            .into_iter()
            .filter_map(Path::parent)
            .map(|package| Self {
                package: package.to_owned(),
                files: Vec::new(),
            })
            .collect();
        for source in sources {
            let owner = packages
                .iter_mut()
                .filter(|package| source.starts_with(&package.package))
                .max_by_key(|package| package.package.components().count());
            // A file deleted from the tree is still listed.
            let (Some(owner), true) = (owner, root.join(source).is_file()) else {
                continue;
            };
            let text = std::fs::read_to_string(root.join(source))
                .with_context(|| source.display().to_string())?;
            let file = source.strip_prefix(&owner.package)?.to_owned();
            owner.files.push((file, text));
        }
        packages.retain(|package| {
            package
                .files
                .iter()
                .any(|(_, text)| text.contains("Red-check"))
        });
        Ok(packages)
    }

    /// The breaks its tests name.
    ///
    /// # Errors
    ///
    /// As [`Break::all_in`] fails.
    pub fn breaks(&self) -> Result<Vec<Break>> {
        let mut breaks = Vec::new();
        for (file, text) in &self.files {
            breaks.extend(
                Break::all_in(file, text).with_context(|| self.package.display().to_string())?,
            );
        }
        Ok(breaks)
    }

    /// Where its comments name a break in words alone, which no machine tries: a file, from the
    /// package's directory, and a line from 1.
    #[must_use]
    pub fn in_words(&self) -> Vec<(&Path, usize)> {
        let files = self.files.iter();
        files
            .flat_map(|(file, text)| {
                in_words(text)
                    .into_iter()
                    .map(|line| (file.as_path(), line))
            })
            .collect()
    }

    /// The name of the test that runs `site`: its own, or that of the test that names it as one of
    /// its cases, in its file before any other.
    #[must_use]
    pub fn test_of(&self, site: &Site) -> Option<String> {
        let mut files: Vec<_> = self.files.iter().collect();
        files.sort_by_key(|(file, _)| *file != site.file);
        let tests: Vec<(Site, &str)> = files
            .into_iter()
            .flat_map(|(file, text)| {
                let tests = Site::tests_in(file, text);
                tests.into_iter().map(move |test| (test, text.as_str()))
            })
            .collect();
        // Another test above it may have its name in a comment.
        tests
            .iter()
            .find(|(test, _)| test == site)
            .or_else(|| {
                tests
                    .iter()
                    .find(|(test, text)| test.names(text, &site.function))
            })
            .map(|(test, _)| test.function.clone())
    }
}
