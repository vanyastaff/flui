//! Which lines of the project its tests ran (`flui test --coverage`).
//!
//! The project's own crates are built to count ([`instrumented`]), each test's process adds its
//! counts to a file as it ends, and the toolchain's LLVM reads them. What a build without tests
//! leaves out is not the app's, so it is left out here too ([`AppSources`]): a test runs its own lines
//! always.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use console::style;
use object::read::archive::ArchiveFile;
use object::{Object as _, ObjectSection as _};
use serde_json::json;

use super::CoverageReport;
use super::app_sources::AppSources;
use super::instrumented::{COUNTS, StandIn};
use super::programs::{Build, Program, Project};

use crate::build::util::environment::rust_sysroot;
use crate::error::{CliError, CliResult, ResultExt};
use crate::interrupt::Stop;
use crate::process_tree::{End, follow_stdout};
use crate::runner::CargoCommand;
use crate::ui;
use crate::watch::canonical_or_given;

/// How many files a person is told of; the report holds all of them.
const FILES_TOLD: usize = 20;

/// How many stretches of lines a person is told of in a file.
const STRETCHES_TOLD: usize = 8;

/// Counts the lines that a run's tests run.
#[derive(Debug)]
pub(super) struct Coverage<'a> {
    project: &'a Project,
    stand_in: StandIn,
    tools: Tools,
    /// Holds what is not kept, the counts of the tests among it.
    scratch: tempfile::TempDir,
    /// The directory the tests write their counts to, and the names of the files there.
    counts: PathBuf,
    count_files: String,
    /// Where the report is written.
    file: PathBuf,
}

/// The programs of the compiler's own LLVM, which alone is sure to read what it counts.
#[derive(Debug)]
struct Tools {
    merge: PathBuf,
    export: PathBuf,
}

/// How often each line of a project ran.
#[derive(Debug, Default, PartialEq, Eq)]
struct Lines {
    /// By the file, and by the line where there is code on it.
    files: BTreeMap<PathBuf, BTreeMap<u32, u64>>,
}

impl<'a> Coverage<'a> {
    /// Of the tests of `project`, reported as `report` says. The report of an earlier run is removed.
    ///
    /// # Errors
    ///
    /// [`CliError::ToolNotFound`] when the toolchain has not the tools, and the directory that
    /// cannot be made.
    pub(super) fn try_of(project: &'a Project, report: &CoverageReport) -> CliResult<Self> {
        let directory = project.target_directory().join("flui-coverage");
        let file = match report {
            CoverageReport::WithTheBuild => directory.join("lcov.info"),
            CoverageReport::To(file) => file.clone(),
        };
        super::remove_earlier(&file)?;
        let tools = Tools::try_of(project)?;
        let scratch = std::fs::create_dir_all(&directory)
            .and_then(|()| {
                tempfile::Builder::new()
                    .prefix("counts-")
                    .tempdir_in(&directory)
            })
            .context("failed to create a directory")?;
        let counts = scratch.path().join("counts");
        std::fs::create_dir(&counts).context("failed to create a directory")?;
        // Several processes of one program share a file, which each adds its counts to as it ends:
        // `%m` is the program, and one of eight files is taken by the process's number.
        let count_files = counts.join("%8m.profraw");
        let count_files = count_files.to_str().map(str::to_owned);
        let stand_in = StandIn::try_new(project.directory(), &directory)
            .context("failed to have the compiler count lines")?;
        Ok(Self {
            project,
            stand_in,
            tools,
            scratch,
            counts,
            count_files: count_files.ok_or_else(|| {
                let name = directory.display();
                CliError::command_failed(format!("the path {name} is not Unicode"), None)
            })?,
            file,
        })
    }

    /// `cargo`, a `cargo test`, whose programs count the lines of the project they run.
    pub(super) fn counted(&self, cargo: CargoCommand) -> CargoCommand {
        self.stand_in.compiles_for(cargo)
    }

    /// Has the tests of `program` write down what they count.
    pub(super) fn count(&self, program: &mut Program) {
        program.set_variable(COUNTS, &self.count_files);
    }

    /// Writes the report of what the programs of `build` counted, and tells of it. Nothing where
    /// none counted.
    ///
    /// # Errors
    ///
    /// What the tools answered, the file that cannot be written, and [`CliError::Interrupted`] once
    /// `stop` says so.
    pub(super) fn report(&self, build: &Build, stop: &Stop) -> CliResult<()> {
        let mut counts = std::fs::read_dir(&self.counts).context("failed to read the counts")?;
        if counts.next().is_none() {
            return Ok(());
        }
        let merged = self.scratch.path().join("merged.profdata");
        let mut merge = Command::new(&self.tools.merge);
        // One program that was stopped as it wrote leaves a file that holds nothing.
        merge
            .args(["merge", "--sparse", "--failure-mode=all", "--output"])
            .arg(&merged)
            .arg(&self.counts);
        run(merge, stop)?;
        // The names may be more than one command holds.
        let objects = self.scratch.path().join("objects.txt");
        self.name_objects(build, &objects)
            .context("failed to read what the tests were built of")?;
        let mut named = std::ffi::OsString::from("@");
        named.push(&objects);
        let mut export = Command::new(&self.tools.export);
        export
            .args([
                "export",
                "--format=lcov",
                "--skip-functions",
                "--instr-profile",
            ])
            .arg(&merged)
            .arg(named);
        let mut lines = Lines::read(&run(export, stop)?);
        lines.keep_the_apps(self.project, build);

        if let Some(directory) = self.file.parent() {
            std::fs::create_dir_all(directory).context("failed to create a directory")?;
        }
        std::fs::write(&self.file, lines.report())
            .with_context(|| format!("failed to write the report {}", self.file.display()))?;
        ui::emit("test.coverage", &lines.told(&self.file));
        Ok(ui::note(lines.title(), lines.summary(&self.file))?)
    }

    /// Writes to `file` the arguments that name what tells where the project's lines are: the
    /// programs the tests are and start, and the objects of the project's libraries. A linker takes
    /// only the objects something refers to, so the programs alone hide a module that no test comes
    /// near.
    fn name_objects(&self, build: &Build, file: &Path) -> io::Result<()> {
        let mut arguments = Vec::new();
        let mut name = |object: &Path| {
            arguments.extend_from_slice(b"--object\n");
            arguments.extend(quoted(object));
            arguments.push(b'\n');
        };
        build.run_by_the_tests().for_each(&mut name);
        for (at, library) in self.project.libraries(build).into_iter().enumerate() {
            let directory = self.scratch.path().join(format!("library-{at}"));
            std::fs::create_dir(&directory)?;
            for object in mapped_objects(library, &directory)? {
                name(&object);
            }
        }
        std::fs::write(file, arguments)
    }
}

/// Copies the objects of `library` that map its lines to `directory`. LLVM's own reader stops at the
/// first member of a library that maps none, which is where rustc keeps what it says of the crate.
fn mapped_objects(library: &Path, directory: &Path) -> io::Result<Vec<PathBuf>> {
    let library = std::fs::read(library)?;
    let members = ArchiveFile::parse(&*library).map_err(io::Error::other)?;
    let mut objects = Vec::new();
    for member in members.members() {
        let member = member.map_err(io::Error::other)?;
        let member = member.data(&*library).map_err(io::Error::other)?;
        if maps_lines(member) {
            let object = directory.join(objects.len().to_string());
            std::fs::write(&object, member)?;
            objects.push(object);
        }
    }
    Ok(objects)
}

/// Whether `object` tells where the lines are that it counts.
fn maps_lines(object: &[u8]) -> bool {
    object::File::parse(object).is_ok_and(|object| {
        // Windows shortens it, and has what follows a `$` order the parts of one section.
        let is_map = |name: &str| name == "__llvm_covmap" || name.starts_with(".lcovmap");
        object
            .sections()
            .any(|section| section.name().is_ok_and(is_map))
    })
}

/// `path` as LLVM reads one in a file of arguments, by the rules of the system's own shell.
fn quoted(path: &Path) -> Vec<u8> {
    let mut quoted = vec![b'"'];
    for &byte in path.as_os_str().as_encoded_bytes() {
        if cfg!(not(windows)) && matches!(byte, b'"' | b'\\') {
            quoted.push(b'\\');
        }
        quoted.push(byte);
    }
    quoted.push(b'"');
    quoted
}

impl Tools {
    fn try_of(project: &Project) -> CliResult<Self> {
        let sysroot = rust_sysroot(project.directory())?;
        let beside = sysroot.join("lib/rustlib").join(project.host()).join("bin");
        let find = |variable: &str, name: &str| {
            if let Some(named) = std::env::var_os(variable) {
                return Ok(PathBuf::from(named));
            }
            let tool = beside.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
            if tool.is_file() {
                return Ok(tool);
            }
            Err(CliError::ToolNotFound {
                tool: name.to_owned(),
                suggestion: format!(
                    "`rustup component add llvm-tools` in the project adds the one of its \
                     toolchain, and `{variable}` names another"
                ),
            })
        };
        Ok(Self {
            merge: find("LLVM_PROFDATA", "llvm-profdata")?,
            export: find("LLVM_COV", "llvm-cov")?,
        })
    }
}

impl Lines {
    /// Of `report`, in the format of `lcov`: a line `SF:` names a file, and a line `DA:` tells the
    /// number of a line of it and how often that ran.
    fn read(report: &str) -> Self {
        let mut files: BTreeMap<PathBuf, BTreeMap<u32, u64>> = BTreeMap::new();
        let mut file = PathBuf::new();
        for line in report.lines() {
            if let Some(name) = line.strip_prefix("SF:") {
                file = PathBuf::from(name);
            } else if let Some((line, count)) = line
                .strip_prefix("DA:")
                .and_then(|counted| counted.split_once(','))
                && let (Ok(line), Ok(count)) = (line.parse(), count.parse::<u64>())
            {
                let lines = files.entry(file.clone()).or_default();
                let counted: &mut u64 = lines.entry(line).or_default();
                *counted = counted.saturating_add(count);
            }
        }
        Self { files }
    }

    /// Leaves out what is not of the libraries and the programs `build` built for `project`, and
    /// what of them is for tests alone. A file is then named from the root of the workspace.
    fn keep_the_apps(&mut self, project: &Project, build: &Build) {
        let sources = project.sources(build);
        let root = canonical_or_given(project.root());
        let written_by_cargo: Vec<PathBuf> = project
            .build_directories()
            .map(canonical_or_given)
            .collect();
        let sources = AppSources::of(&sources, |file| std::fs::read_to_string(file).ok());
        let files = std::mem::take(&mut self.files).into_iter();
        self.files = files
            .filter_map(|(file, mut lines)| {
                let file = canonical_or_given(&file);
                let is_generated = written_by_cargo.iter().any(|into| file.starts_with(into));
                lines.retain(|&line, _| !is_generated && sources.holds(&file, line));
                let name = file.strip_prefix(&root).unwrap_or(&file).to_path_buf();
                (!lines.is_empty()).then_some((name, lines))
            })
            .collect();
    }

    /// The report, in the format of `lcov`.
    fn report(&self) -> String {
        let mut report = String::new();
        for (file, lines) in &self.files {
            // Writing to a `String` cannot fail.
            let _ = writeln!(report, "SF:{}", file.display());
            for (line, count) in lines {
                let _ = writeln!(report, "DA:{line},{count}");
            }
            let _ = writeln!(
                report,
                "LF:{}\nLH:{}\nend_of_record",
                lines.len(),
                ran(lines)
            );
        }
        report
    }

    /// How many lines hold code, and how many of them ran.
    fn sum(&self) -> (usize, usize) {
        let lines = self.files.values();
        lines.fold((0, 0), |(of, all_ran), lines| {
            (of + lines.len(), all_ran + ran(lines))
        })
    }

    /// The event `test.coverage`: `file` holds the report.
    fn told(&self, file: &Path) -> serde_json::Value {
        let (lines, ran_of_all) = self.sum();
        let files = self.files.iter().map(|(file, lines)| {
            json!({
                "file": file.to_string_lossy(),
                "lines": lines.len(),
                "ran": ran(lines),
                "missed": missed(lines),
            })
        });
        json!({
            "report": file.to_string_lossy(),
            "lines": lines,
            "ran": ran_of_all,
            "files": files.collect::<Vec<_>>(),
        })
    }

    fn title(&self) -> String {
        let (lines, ran) = self.sum();
        if lines == 0 {
            return "No line of the project was counted".to_owned();
        }
        format!(
            "The tests ran {} of the app's {lines} lines",
            percent(ran, lines)
        )
    }

    /// The files whose lines did not all run, that with the most of them first, and where `file` is.
    fn summary(&self, file: &Path) -> String {
        let mut short: Vec<_> = self
            .files
            .iter()
            .filter(|(_, lines)| ran(lines) < lines.len())
            .collect();
        short.sort_by_key(|(_, lines)| std::cmp::Reverse(lines.len() - ran(lines)));
        let told = &short[..short.len().min(FILES_TOLD)];
        let names = told.iter().map(|(file, _)| file.display().to_string());
        let names: Vec<String> = names.collect();
        let width = names.iter().map(|name| name.chars().count()).max();
        let width = width.unwrap_or_default();
        let mut summary = String::new();
        for (name, (_, lines)) in names.iter().zip(told) {
            let ran = percent(ran(lines), lines.len());
            let _ = writeln!(
                summary,
                "{ran:>6}  {name:<width$}  {}",
                stretches(&missed(lines))
            );
        }
        if short.len() > told.len() {
            let _ = writeln!(summary, "and {} more files", short.len() - told.len());
        }
        let _ = write!(summary, "Report: {}", style(file.display()).cyan());
        summary
    }
}

/// How many of `lines` ran.
fn ran(lines: &BTreeMap<u32, u64>) -> usize {
    lines.values().filter(|&&count| count > 0).count()
}

/// The stretches of `lines` that did not run, each by its first line and its last. One with no code
/// on it parts no two others.
fn missed(lines: &BTreeMap<u32, u64>) -> Vec<(u32, u32)> {
    let mut stretches: Vec<(u32, u32)> = Vec::new();
    let mut has_ended = true;
    for (&line, &count) in lines {
        match stretches.last_mut() {
            _ if count > 0 => has_ended = true,
            Some(stretch) if !has_ended => stretch.1 = line,
            _ => {
                stretches.push((line, line));
                has_ended = false;
            }
        }
    }
    stretches
}

/// The first of `stretches`, as a person reads them.
fn stretches(stretches: &[(u32, u32)]) -> String {
    let told = stretches.iter().take(STRETCHES_TOLD);
    let mut told: Vec<String> = told
        .map(|(first, last)| {
            if first == last {
                first.to_string()
            } else {
                format!("{first}-{last}")
            }
        })
        .collect();
    if stretches.len() > STRETCHES_TOLD {
        told.push("…".to_owned());
    }
    told.join(", ")
}

/// How much `part` is of `whole`, rounded down: only all of it is 100%.
fn percent(part: usize, whole: usize) -> String {
    let tenths = part * 1000 / whole.max(1);
    format!("{}.{}%", tenths / 10, tenths % 10)
}

/// What `tool` printed, which runs until `stop`. What it says of a failure goes where this program's
/// own does.
fn run(tool: Command, stop: &Stop) -> CliResult<String> {
    ui::debug(format!("running: {tool:?}"));
    let name = tool.get_program().to_string_lossy().into_owned();
    let mut printed = Vec::new();
    let end = follow_stdout(tool, stop, |chunk| printed.extend_from_slice(chunk))
        .with_context(|| format!("failed to start {name}"))?;
    match end {
        End::Ended(status) if status.success() => {
            Ok(String::from_utf8_lossy(&printed).into_owned())
        }
        // Ctrl-C reaches the tool as well.
        End::Ended(status) if !stop.is_set() => Err(CliError::command_failed(
            format!("{name} did not read what the tests counted: {status}"),
            status.code(),
        )),
        _ => Err(CliError::Interrupted),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(counted: &[(u32, u64)]) -> BTreeMap<u32, u64> {
        counted.iter().copied().collect()
    }

    #[test]
    fn a_stretch_goes_on_over_lines_without_code() {
        for (counted, expected) in [
            (
                &[(1, 0), (2, 0), (7, 0), (8, 1), (9, 0)][..],
                &[(1, 7), (9, 9)][..],
            ),
            (&[(1, 2), (2, 1)], &[]),
            (&[(1, 1), (4, 0)], &[(4, 4)]),
        ] {
            assert_eq!(missed(&lines(counted)), expected, "{counted:?}");
        }
    }

    #[test]
    fn a_report_reads_as_what_wrote_it() {
        let text = "SF:src/a.rs\nFNF:1\nDA:1,3\nDA:2,0\nBRF:0\nLF:2\nLH:1\nend_of_record\n\
                    SF:src/b.rs\nDA:9,1\nLF:1\nLH:1\nend_of_record\n";
        let read = Lines::read(text);
        let expected = BTreeMap::from([
            (PathBuf::from("src/a.rs"), lines(&[(1, 3), (2, 0)])),
            (PathBuf::from("src/b.rs"), lines(&[(9, 1)])),
        ]);
        assert_eq!(read.files, expected);
        assert_eq!(read.sum(), (3, 2));
        assert_eq!(Lines::read(&read.report()), read);
    }

    /// A person is told of the worst first, and of a few of many.
    #[test]
    fn told_are_the_files_that_miss_the_most() {
        let mut files = BTreeMap::from([
            (PathBuf::from("all.rs"), lines(&[(1, 1)])),
            (PathBuf::from("b.rs"), lines(&[(1, 0), (2, 0), (3, 1)])),
        ]);
        for missing in 0..FILES_TOLD {
            files.insert(format!("few{missing:02}.rs").into(), lines(&[(1, 0)]));
        }
        let apart: Vec<(u32, u64)> = (1..40).map(|line| (line, u64::from(line % 2))).collect();
        files.insert("z.rs".into(), lines(&apart));

        let summary = Lines { files }.summary(Path::new("lcov.info"));
        let told: Vec<&str> = summary.lines().collect();
        assert_eq!(told[0], " 51.2%  z.rs      2, 4, 6, 8, 10, 12, 14, 16, …");
        assert_eq!(told[1], " 33.3%  b.rs      1-2");
        assert_eq!(told[2], "  0.0%  few00.rs  1");
        assert_eq!(told[FILES_TOLD], "and 2 more files");
        assert!(told[FILES_TOLD + 1].starts_with("Report: "), "{summary}");
        assert!(!summary.contains("all.rs"), "{summary}");
    }

    #[test]
    fn only_all_of_the_lines_is_all_of_them() {
        assert_eq!(percent(1999, 2000), "99.9%");
        assert_eq!(percent(2000, 2000), "100.0%");
        assert_eq!(percent(0, 0), "0.0%");
    }
}
