//! Which lines of the project its tests ran (`flui test --coverage`).
//!
//! The project's own crates are built to count ([`Role::CountingLines`]), each test's process adds its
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
use serde_json::json;

use super::CoverageReport;
use super::app_sources::AppSources;
use super::counts::{Counts, counts_nothing, llvm_profdata, llvm_tool, run};
use super::instrumentation::Instrumentation;
use super::programs::{Build, Program, Project};

use crate::compiler_stand_in::{Role, StandIn};
use crate::error::{CliResult, ResultExt};
use crate::interrupt::Stop;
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
    counts: Counts,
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
        let counts = Counts::try_in(&directory)?;
        let stand_in = StandIn::try_new(Role::CountingLines, project.directory(), &directory)
            .context("failed to have the compiler count lines")?;
        Ok(Self {
            project,
            stand_in,
            tools,
            counts,
            file,
        })
    }
}

impl Instrumentation for Coverage<'_> {
    /// What cargo starts itself writes no counts: a build script is no test, and of the lines a
    /// documentation example runs only some would be told, since rustdoc compiles the example, and
    /// what it takes in of the library, without them.
    fn counted(&self, cargo: CargoCommand) -> CargoCommand {
        // A library compiled for a link that optimizes it holds no object to read its lines from.
        let cargo = ["dev", "test", "release"]
            .into_iter()
            .fold(cargo, |cargo, profile| {
                let configuration = format!("profile.{profile}.lto=false");
                cargo.arg("--config").arg(configuration)
            });
        counts_nothing(self.stand_in.compiles_for(cargo))
    }

    fn count(&self, program: &mut Program) {
        self.counts.take_from(program);
    }

    /// Writes the report of what the programs of `build` counted, and tells of it. Nothing where
    /// none counted.
    ///
    /// # Errors
    ///
    /// What the tools answered, the file that cannot be written, and [`CliError::Interrupted`] once
    /// `stop` says so.
    fn report(&self, build: &Build, stop: &Stop) -> CliResult<()> {
        let Some(merged) = self.counts.merged(&self.tools.merge, stop)? else {
            return Ok(());
        };
        // The names may be more than one command holds.
        let objects = self.counts.scratch().join("objects.txt");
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
}

impl Coverage<'_> {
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
            let directory = self.counts.scratch().join(format!("library-{at}"));
            std::fs::create_dir(&directory)?;
            for object in objects_of(library, &directory)? {
                name(&object);
            }
        }
        std::fs::write(file, arguments)
    }
}

/// Copies the objects of `library` to `directory`. LLVM's own reader gives a library up at its first
/// member that counts nothing, and one that is no object, as rustc's notes on a crate may be, by
/// itself.
fn objects_of(library: &Path, directory: &Path) -> io::Result<Vec<PathBuf>> {
    let library = std::fs::read(library)?;
    let members = ArchiveFile::parse(&*library).map_err(io::Error::other)?;
    let mut objects = Vec::new();
    for member in members.members() {
        let member = member.map_err(io::Error::other)?;
        let member = member.data(&*library).map_err(io::Error::other)?;
        if object::File::parse(member).is_ok() {
            let object = directory.join(objects.len().to_string());
            std::fs::write(&object, member)?;
            objects.push(object);
        }
    }
    Ok(objects)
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
        Ok(Self {
            merge: llvm_profdata(project)?,
            export: llvm_tool(project, "LLVM_COV", "llvm-cov")?,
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
    // Wide enough for any count: `usize` has 32 bits on some machines.
    let tenths = part as u128 * 1000 / whole.max(1) as u128;
    format!("{}.{}%", tenths / 10, tenths % 10)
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
    fn a_name_is_read_back_whole() {
        let named = if cfg!(windows) {
            (r"C:\my app\a.exe", r#""C:\my app\a.exe""#)
        } else {
            (r#"/my "app"/a\b"#, r#""/my \"app\"/a\\b""#)
        };
        let (path, expected) = named;
        assert_eq!(quoted(Path::new(path)), expected.as_bytes());
    }

    #[test]
    fn only_all_of_the_lines_is_all_of_them() {
        assert_eq!(percent(1999, 2000), "99.9%");
        assert_eq!(percent(2000, 2000), "100.0%");
        assert_eq!(percent(0, 0), "0.0%");
    }
}
