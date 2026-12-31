//! The packages of a checkout and the breaks their tests name.

use std::cell::OnceCell;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, ensure};

use crate::scan::{Break, Site, function, in_words};

/// The Rust files of one package, as they are in the working tree.
#[derive(Debug)]
pub struct Sources {
    /// The package's directory, from the root of the checkout.
    pub package: PathBuf,
    /// Each file from the package's directory, with its text.
    files: Vec<(PathBuf, String)>,
    /// Each test with the place of its file among them, read once for all that are asked about.
    tests: OnceCell<Vec<(usize, Site)>>,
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
                tests: OnceCell::new(),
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
    /// its cases, in its file before any other. A case in the table of a test binary with a `main` of
    /// its own is a test by itself.
    #[must_use]
    pub fn test_of(&self, site: &Site) -> Option<String> {
        let tests = self.tests.get_or_init(|| {
            let files = self.files.iter().enumerate();
            files
                .flat_map(|(at, (file, text))| {
                    let tests = Site::tests_in(file, text);
                    tests.into_iter().map(move |test| (at, test))
                })
                .collect()
        });
        // Another test above it may have its name in a comment.
        if tests.iter().any(|(_, test)| test == site) {
            return Some(site.function.clone());
        }
        let names = |(at, test): &&(usize, Site)| test.names(&self.files[*at].1, &site.function);
        let (own, others): (Vec<_>, Vec<_>) =
            tests.iter().partition(|(_, test)| test.file == site.file);
        (own.iter().copied().find(names))
            // A file with a function of that name of its own means that one.
            .or_else(|| {
                let own = format!("fn {}(", site.function);
                (others.iter().copied())
                    .filter(|(at, _)| !self.files[*at].1.contains(&own))
                    .find(names)
            })
            .map(|(_, test)| test.function.clone())
            .or_else(|| self.test_of_a_table(site, tests))
            .or_else(|| {
                self.is_a_trial(&site.function)
                    .then(|| site.function.clone())
            })
    }

    /// The test that runs the constant table in which `site` stands, or names the function that
    /// gathers that table with others.
    fn test_of_a_table(&self, site: &Site, tests: &[(usize, Site)]) -> Option<String> {
        let (_, text) = self.files.iter().find(|(file, _)| *file == site.file)?;
        let quoted = format!("\"{}\"", site.function);
        let above = text.split_once(&quoted)?.0;
        let table = (above.lines().rev())
            .find_map(|line| line.split_once("const ")?.1.split_once(": ["))?
            .0;
        let named = format!("{}::{table}", site.file.file_stem()?.to_str()?);
        self.files
            .iter()
            .enumerate()
            .find_map(|(at, (_, text))| {
                let above = text.split_once(&named)?.0;
                let gathers = above.lines().rev().find_map(function)?;
                tests
                    .iter()
                    .filter(|(of, _)| *of == at)
                    .map(|(_, test)| test)
                    .find(|test| test.function == gathers || test.names(text, gathers))
            })
            .map(|test| test.function.clone())
    }

    /// Whether a test binary with a `main` of its own runs `function` as a test of that name: the
    /// table of its trials holds the name in quotes.
    fn is_a_trial(&self, function: &str) -> bool {
        let quoted = format!("\"{function}\"");
        let holds = |part: &str| self.files.iter().any(|(_, text)| text.contains(part));
        holds("libtest_mimic::Trial::test(") && holds(&quoted)
    }
}
