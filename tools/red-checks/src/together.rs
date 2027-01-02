//! The breaks of a package judged on one build, each behind its switch.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use anyhow::{Context as _, Result, ensure};
use serde_json::Value;

use crate::scan::Break;
use crate::switch::{SwitchedFile, VARIABLE};
use crate::tree::{LIST, RUN, Tree, filter_of, listed_in, output, tail};
use crate::verdict::Verdict;

/// A file that breaks change, and what of them stands in it.
struct ChangedFile {
    whole: String,
    /// As each break leaves it, by the break's number.
    broken: Vec<(usize, String)>,
    switched_file: SwitchedFile,
}

impl Tree {
    /// Judges on one build those of `package`'s `breaks` that have a switch, each with the test
    /// that runs it, and `says` the verdict of each a test noticed or skipped for want of a
    /// capability, by its place in `breaks`. Answers the places of the others, to be
    /// [judged](Self::judge) alone: what cannot be switched, does not build so, or went unnoticed.
    ///
    /// # Errors
    ///
    /// A break no longer applies, a file cannot be written, or cargo does not start.
    pub fn judge_together(
        &self,
        package: &Path,
        breaks: &[(&Break, &str)],
        mut says: impl FnMut(usize, &Verdict),
    ) -> Result<Vec<usize>> {
        let mut files = self.switched(package, breaks)?;
        let built = self.built_with_switches(package, &mut files);
        let judged = built.and_then(|()| self.judged(package, breaks, &files, &mut says));
        for (file, changed) in &files {
            std::fs::write(self.root.join(file), &changed.whole)?;
        }
        judged
    }

    /// The files that `breaks` change, those of code that runs with the tests and not as they are
    /// built.
    fn switched(
        &self,
        package: &Path,
        breaks: &[(&Break, &str)],
    ) -> Result<BTreeMap<PathBuf, ChangedFile>> {
        let mut files = BTreeMap::new();
        for (number, (named, _)) in breaks.iter().enumerate() {
            let file = named.file_from_checkout(package);
            if file.extension().is_none_or(|kind| kind != "rs") || self.is_run_by_a_build(&file) {
                continue;
            }
            let at = self.root.join(&file);
            let whole = std::fs::read_to_string(&at).with_context(|| file.display().to_string())?;
            let broken = named.apply(&whole)?;
            files
                .entry(file)
                .or_insert_with(|| ChangedFile {
                    switched_file: SwitchedFile::of(&whole, &[]),
                    whole,
                    broken: Vec::new(),
                })
                .broken
                .push((number, broken));
        }
        for changed_file in files.values_mut() {
            changed_file.switched_file =
                SwitchedFile::of(&changed_file.whole, &changed_file.broken);
        }
        files.retain(|_, changed_file| !changed_file.switched_file.held.is_empty());
        Ok(files)
    }

    /// Whether `file` is a build script or a macro's: it asks for its switch before a test runs.
    fn is_run_by_a_build(&self, file: &Path) -> bool {
        let is_a_macros = file.ancestors().any(|above| {
            std::fs::read_to_string(self.root.join(above).join("Cargo.toml")).is_ok_and(
                |manifest| {
                    (manifest.lines()).any(|line| line.replace(' ', "") == "proc-macro=true")
                },
            )
        });
        is_a_macros || file.ends_with("build.rs")
    }

    /// Builds the package's tests with the breaks in `files`, leaving out those that do not
    /// compile.
    fn built_with_switches(
        &self,
        package: &Path,
        files: &mut BTreeMap<PathBuf, ChangedFile>,
    ) -> Result<()> {
        loop {
            for (file, changed) in files.iter() {
                let at = self.root.join(file);
                // One that did not change since the last build is not built again.
                if std::fs::read_to_string(&at)? != changed.switched_file.text {
                    std::fs::write(at, &changed.switched_file.text)?;
                }
            }
            let build = output(self.cargo(package).args([
                "test",
                "--no-run",
                "--locked",
                "--all-features",
                "--message-format=json",
            ]))?;
            if build.status.success() {
                return Ok(());
            }
            let mut fell = false;
            let errors = errors(&String::from_utf8_lossy(&build.stdout));
            for (file, bytes) in errors.iter().filter_map(place_of) {
                let file = file.strip_prefix(&self.root).unwrap_or(&file);
                let Some(changed_file) = files.get_mut(file) else {
                    continue;
                };
                let at_fault = changed_file.switched_file.at_fault(&bytes);
                changed_file
                    .broken
                    .retain(|(number, _)| !at_fault.contains(number));
                fell |= !at_fault.is_empty();
            }
            ensure!(
                fell,
                "{}: the tests do not build\n{}\n{}",
                package.display(),
                errors
                    .iter()
                    .filter_map(|error| error["rendered"].as_str())
                    .collect::<String>(),
                tail(&build)
            );
            for changed_file in files.values_mut() {
                changed_file.switched_file =
                    SwitchedFile::of(&changed_file.whole, &changed_file.broken);
            }
        }
    }

    fn judged(
        &self,
        package: &Path,
        breaks: &[(&Break, &str)],
        files: &BTreeMap<PathBuf, ChangedFile>,
        says: &mut impl FnMut(usize, &Verdict),
    ) -> Result<Vec<usize>> {
        let mut held: Vec<usize> = files
            .values()
            .flat_map(|changed_file| changed_file.switched_file.held.iter().copied())
            .collect();
        held.sort_unstable();
        let mut left: Vec<usize> = (0..breaks.len())
            .filter(|place| held.binary_search(place).is_err())
            .collect();
        if held.is_empty() {
            return Ok(left);
        }
        let mut tests: Vec<&str> = held.iter().map(|&number| breaks[number].1).collect();
        tests.sort_unstable();
        tests.dedup();
        let test_build = TestBuild::of(self, package, &tests)?;
        let whole = test_build.run(&filter_of(&tests), None)?;
        let fails = String::from_utf8_lossy(&whole.stderr).into_owned();
        for number in held {
            let (named, test) = breaks[number];
            // One that the switches themselves disturb, as a count of allocations.
            let is_disturbed = !whole.status.success()
                && (fails.split_whitespace()).any(|word| word.rsplit("::").next() == Some(test));
            if !is_disturbed {
                let run = test_build.run(&test_build.filter_of(test), Some(number))?;
                let verdict = Verdict::of(&run, package, &named.site, test);
                if verdict.is_proof() || verdict.is_skipped() {
                    says(number, &verdict);
                    continue;
                }
            }
            left.push(number);
        }
        left.sort_unstable();
        Ok(left)
    }
}

/// The one build of a package's tests, with what cargo knows of it: asked once, and not before
/// each test.
struct TestBuild<'a> {
    tree: &'a Tree,
    package: &'a Path,
    metadata: PathBuf,
    binaries: PathBuf,
    /// Each test, with the binary that holds it.
    tests: Vec<(String, String)>,
}

impl<'a> TestBuild<'a> {
    fn of(tree: &'a Tree, package: &'a Path, tests: &[&str]) -> Result<Self> {
        let known = tree.root.join("target");
        let mut test_build = Self {
            tree,
            package,
            metadata: known.join("red-checks-metadata.json"),
            binaries: known.join("red-checks-binaries.json"),
            tests: Vec::new(),
        };
        let metadata = [
            "metadata",
            "--format-version=1",
            "--locked",
            "--all-features",
        ];
        let binaries = ["--list-type", "binaries-only", "--message-format", "json"];
        for (file, said) in [
            (
                &test_build.metadata,
                output(tree.cargo(package).args(metadata))?,
            ),
            (
                &test_build.binaries,
                output(tree.nextest(package, "list").args(binaries))?,
            ),
        ] {
            ensure!(said.status.success(), "{}", tail(&said));
            std::fs::write(file, said.stdout)?;
        }
        let list = output(test_build.nextest("list").args(LIST).arg(filter_of(tests)))?;
        ensure!(list.status.success(), "{}", tail(&list));
        test_build.tests = listed_in(&list);
        Ok(test_build)
    }

    /// Runs what `filter` takes, with the break of that number `on`.
    fn run(&self, filter: &str, on: Option<usize>) -> Result<Output> {
        let mut run = self.nextest("run");
        if let Some(number) = on {
            run.env(VARIABLE, number.to_string())
                .args(["--success-output", "immediate"]);
        }
        output(run.args(RUN).args(["-E", filter]))
    }

    fn nextest(&self, command: &str) -> Command {
        let mut nextest = self.tree.cargo(self.package);
        nextest
            .args(["nextest", command, "--cargo-metadata"])
            .arg(&self.metadata)
            .arg("--binaries-metadata")
            .arg(&self.binaries);
        nextest
    }

    /// `test` where it stands: cargo-nextest asks each binary that a filter leaves for its tests.
    fn filter_of(&self, test: &str) -> String {
        let binaries: Vec<String> = (self.tests.iter())
            .filter(|(_, path)| path.rsplit("::").next() == Some(test))
            .map(|(binary, _)| format!("binary_id(={binary})"))
            .collect();
        format!("({}) & {}", binaries.join(" | "), filter_of(&[test]))
    }
}

/// The errors that a build told of in cargo's JSON lines, as rustc writes them.
fn errors(said: &str) -> Vec<Value> {
    said.lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .map(|mut line| line["message"].take())
        .filter(|message| message["level"] == "error")
        .collect()
}

/// Where `error` stands: the file, as rustc names it, and the bytes.
fn place_of(error: &Value) -> Option<(PathBuf, Range<usize>)> {
    let spans = error["spans"].as_array()?;
    let span = (spans.iter())
        .find(|span| span["is_primary"] == true)
        .or(spans.first())?;
    place(span)
}

/// Where `span` stands in the code, the call of the outermost macro where one wrote it.
fn place(span: &Value) -> Option<(PathBuf, Range<usize>)> {
    let within = &span["expansion"]["span"];
    if within.is_object() {
        return place(within);
    }
    let byte = |name: &str| usize::try_from(span[name].as_u64()?).ok();
    let file = PathBuf::from(span["file_name"].as_str()?);
    Some((file, byte("byte_start")?..byte("byte_end")?))
}
