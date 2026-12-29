//! `flui drive trace`: what is done with a trace a drive session kept (ADR-0241): written as a test,
//! or done again in the running app.

use std::fmt::Display;
use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use flui_driver::trace::{
    self, CodegenOptions, ReplayReport, Trace, TraceOptions, TraceSummary, is_test_name,
};
use serde_json::json;

use crate::agent::drive_session;
use crate::build::platform::BuildUnit;
use crate::build::util::cargo;
use crate::error::{CliError, CliResult, ResultExt as _};
use crate::ui;

mod show;

/// The trace a drive session keeps, as `flui drive session start` was asked for it.
#[derive(Debug, Clone, clap::Args)]
pub(super) struct Kept {
    /// Keep a trace of the session in this new directory, such as `login.flui-trace`:
    /// `flui drive trace show` tells what each step did, and `flui drive trace codegen` writes a test
    /// from it
    #[arg(long = "trace", value_name = "DIR")]
    dir: Option<PathBuf>,
    /// Keep the app's text and what is typed in the trace. Without it a trace holds of them only what
    /// the commands name themselves, and a test finds an element named by its handle by its identifier
    /// or its role alone
    #[arg(long, requires = "dir")]
    keep_text: bool,
    /// Keep the screenshots the commands take, and pictures of the window around each act, wait and
    /// failure, in the trace, its text still left out
    #[arg(long, requires = "dir")]
    keep_captures: bool,
}

impl Kept {
    pub(super) fn options(&self) -> Option<TraceOptions> {
        let dir = self.dir.as_ref()?;
        Some(
            TraceOptions::new(dir)
                .keep_text(self.keep_text)
                .keep_captures(self.keep_captures),
        )
    }

    /// Whether the trace leaves out what a test would find most elements by.
    pub(super) fn leaves_text_out(&self) -> bool {
        self.dir.is_some() && !self.keep_text
    }
}

/// Says of a trace that starts without `--keep-text` what a test written from it will lack.
pub(in crate::commands) fn say_text_is_left_out() -> io::Result<()> {
    ui::info(
        "The trace leaves out what the app shows and what is typed, but keeps the names the \
         commands give. A test written from it finds an element named by its handle by its \
         identifier or its role alone; `--keep-text` keeps the rest",
    )
}

/// Says where a trace that ended is, unless it was removed, and what it lacks: gaps of its own rows and
/// captures, and what the app's recording lost before it came.
pub(in crate::commands) fn say_kept(trace: &TraceSummary) -> io::Result<()> {
    let Some(dir) = &trace.dir else {
        return Ok(());
    };
    ui::success(format!(
        "Kept {} commands in {}, which `flui drive trace codegen` writes as a test",
        trace.commands,
        dir.display()
    ))?;
    if trace.gaps > 0 {
        ui::warning(format!(
            "{} events and captures are missing from it, marked where each was: sent faster than they \
             were taken, or captures it could not hold",
            trace.gaps
        ))?;
    }
    let lost = trace.recording.as_ref().map_or(0, |recording| {
        recording
            .lost_rows
            .saturating_add(recording.native_lost_rows)
    });
    if lost > 0 {
        ui::warning(format!(
            "The recording of its input lost {lost} rows, so the recording cannot be replayed; the \
             commands can"
        ))?;
    }
    Ok(())
}

/// What is done with a trace.
#[derive(Debug, clap::Subcommand)]
pub(super) enum TraceTask {
    /// Write a Rust test that does what a trace did
    ///
    /// The test is a scenario of `flui::testing`: each act is done to the element it was done to, and each
    /// check that held is an assertion. With `--root` it runs in memory, else on the application it
    /// starts. What cannot be written is a comment that says why.
    Codegen(Codegen),
    /// Show what a trace did, step by step
    ///
    /// Each command is a line: when it was sent, how long it took, what it did and to which element,
    /// and why it failed where it did. With `--step`, what the window held before one of them and what
    /// it changed.
    Show(show::Show),
    /// Do what a trace did again in the running app, and say where it answers otherwise
    ///
    /// Exits 1 at the first answer that is not the trace's. Start the app again first: a replay
    /// begins where the trace did.
    Replay {
        /// The trace, a directory `flui drive session start --trace` or `flui mcp --traces` wrote
        #[arg(value_name = "DIR")]
        trace: PathBuf,
    },
}

#[derive(Debug, clap::Args)]
pub(super) struct Codegen {
    /// The trace, a directory `flui drive session start --trace` or `flui mcp --traces` wrote
    #[arg(value_name = "DIR")]
    trace: PathBuf,
    /// The test's name (default: the directory's)
    #[arg(long)]
    name: Option<String>,
    /// How the test starts the app, as a Rust expression, such as `Launch::headless(|| App)` or
    /// `Launch::cargo_example("gallery")` (default: this package's binary)
    #[arg(long, value_name = "EXPR")]
    launch: Option<String>,
    /// Run the test in memory, with no window and no waiting for real time, on the view this function
    /// answers, by its Rust path, such as `shop::app`
    #[arg(long, value_name = "PATH", conflicts_with = "launch")]
    root: Option<String>,
    /// The new file the test goes to, such as `tests/login.rs` (default: standard output)
    #[arg(short, long, value_name = "FILE")]
    output: Option<PathBuf>,
}

/// Does `task` with its trace, in the app `session`, or discovery, names where it needs one.
///
/// # Errors
///
/// [`CliError::Usage`] for a directory that holds no trace, a name no test can have, a file that is
/// there already, and an app whose binary is not found; [`CliError::Refused`] when a replay does not
/// match, or cannot be made.
pub(super) fn execute(task: TraceTask, session: Option<&Path>) -> CliResult<()> {
    match task {
        TraceTask::Codegen(codegen) => codegen.write(),
        TraceTask::Show(show) => show.execute(),
        TraceTask::Replay { trace } => replay(&trace, session),
    }
}

/// The trace in the directory `dir`.
pub(in crate::commands) fn open(dir: &Path) -> CliResult<Trace> {
    Trace::open(dir).map_err(|error| {
        let why = printable(&error);
        CliError::Usage(format!("no trace reads from {}: {why}", dir.display()))
    })
}

/// `text` with each character a terminal acts on written out, as in `\u{1b}`: a trace may come from
/// elsewhere, and what it holds is in most of what is said of it.
pub(in crate::commands) fn printable(text: &impl Display) -> String {
    let text = text.to_string();
    let mut shown = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || turns_the_line(c) {
            shown.extend(c.escape_default());
        } else {
            shown.push(c);
        }
    }
    shown
}

/// Whether `c` changes the direction of the text after it, which shows a line as another.
fn turns_the_line(c: char) -> bool {
    matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

impl Codegen {
    fn write(self) -> CliResult<()> {
        let trace = open(&self.trace)?;
        let name = match self.name {
            Some(name) => name,
            None => named_after(&self.trace)?,
        };
        let options = match (self.root, self.launch) {
            (Some(root), _) => CodegenOptions::mounted(&name, root),
            (None, Some(launch)) => CodegenOptions::new(&name, launch),
            (None, None) => CodegenOptions::new(&name, this_binary()?),
        };
        let source =
            trace::codegen(&trace, &options).map_err(|error| CliError::Usage(printable(&error)))?;
        let left_out = source
            .lines()
            .filter(|line| line.trim_start().starts_with("// not generated:"))
            .count();
        let mut event = json!({ "name": name, "not_generated": left_out });
        if let Some(file) = &self.output {
            write_new(file, &source)?;
            event["file"] = ui::path(file).into();
            ui::emit("drive.test", &event);
            ui::success(format!(
                "Wrote `{name}` to {}. Its first lines name the dev-dependencies it needs",
                file.display()
            ))?;
        } else if ui::is_json() {
            event["source"] = json!(source);
            ui::emit("drive.test", &event);
        } else {
            let mut out = io::stdout().lock();
            out.write_all(source.as_bytes())
                .and_then(|()| out.flush())
                .context("could not write the test")?;
        }
        if left_out > 0 {
            ui::warning(format!(
                "{left_out} of the trace's commands could not be written, each marked `// not \
                 generated:` with why"
            ))?;
        }
        Ok(())
    }
}

/// Writes `source` to `file`, which is not there yet: a test is edited once it is written. Its directory is made
/// where it is not there either, as `tests` of a new project is not.
pub(super) fn write_new(file: &Path, source: &str) -> CliResult<()> {
    if let Some(directory) = file.parent() {
        fs::create_dir_all(directory)
            .with_context(|| format!("could not make {}", directory.display()))?;
    }
    match File::create_new(file) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            Err(CliError::Usage(format!(
                "{} is there already, and may have been edited: name another file, or remove it",
                file.display()
            )))
        }
        created => created
            .and_then(|mut file| file.write_all(source.as_bytes()))
            .with_context(|| format!("could not write {}", file.display())),
    }
}

/// The name of a test from the trace in `dir`.
fn named_after(dir: &Path) -> CliResult<String> {
    test_name(dir).ok_or_else(|| {
        CliError::Usage(format!(
            "no test is named after {}: name it with `--name`",
            dir.display()
        ))
    })
}

/// The name of a test after `path`: `login_works` for `login-works.flui-trace`; none where it begins with no
/// letter, or is a word a test cannot be named.
pub(super) fn test_name(path: &Path) -> Option<String> {
    let stem = path.file_stem().and_then(|stem| stem.to_str());
    let name: String = stem
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    let is_name = name.starts_with(|c: char| c.is_ascii_alphabetic()) && is_test_name(&name);
    is_name.then_some(name)
}

/// How a test of the package in the current directory starts its binary.
fn this_binary() -> CliResult<String> {
    let here = std::env::current_dir().context("could not read the current directory")?;
    let runtime = tokio::runtime::Runtime::new().context("could not start the runtime")?;
    let target = runtime
        .block_on(cargo::select_target(&here, &BuildUnit::DefaultBinary))
        .map_err(|error| {
            CliError::Usage(format!(
                "say how the test starts the app, such as `--root shop::app` or \
                 `--launch 'Launch::headless(|| App)'`: {error}"
            ))
        })?;
    Ok(format!(
        "Launch::executable(env!(\"CARGO_BIN_EXE_{}\"))",
        target.name()
    ))
}

fn replay(dir: &Path, session: Option<&Path>) -> CliResult<()> {
    let trace = open(dir)?;
    let live = drive_session::find(session)
        .map_err(|error| CliError::Refused(error.into_fields().message))?;
    if live.is_some_and(|live| live.drives_the_app()) {
        return Err(CliError::Refused(
            "a drive session drives the app, and what it holds is not the trace's: `flui drive \
             session stop` ends it"
                .into(),
        ));
    }
    let mut driver = super::connect_to_drive(&crate::agent::find(session)?)?;
    let mut report = trace::replay(&trace, &mut driver).map_err(|error| {
        CliError::Refused(format!("the trace was not replayed: {}", printable(&error)))
    })?;
    if let Some(divergence) = &mut report.divergence {
        divergence.qualify(driver.hello().epoch.mark());
    }
    let unlike = unlike(&report).map(|why| printable(&why));
    ui::emit(
        "drive.replay",
        &json!({
            "matched": report.matched(),
            "replayed": report.replayed,
            "divergence": report.divergence.as_ref().map(|divergence| json!({
                "seq": divergence.seq,
                "method": divergence.method,
                "at": divergence.at,
                "expected": divergence.expected,
                "actual": divergence.actual,
            })),
            "why": unlike,
        }),
    );
    match unlike {
        Some(why) => Err(CliError::Refused(why)),
        None => Ok(ui::success(format!(
            "Replayed {} commands, and the app answered as in the trace",
            report.replayed
        ))?),
    }
}

/// Why `report` is not of the whole trace, answered as it was; `None` when it is.
fn unlike(report: &ReplayReport) -> Option<String> {
    if report.matched() {
        return None;
    }
    if let Some(divergence) = &report.divergence {
        let at = if divergence.at.is_empty() {
            String::new()
        } else {
            format!(" at {}", divergence.at)
        };
        return Some(format!(
            "command {} of the trace, `{}`, is answered otherwise{at}: the trace has {}, the app \
             answers {}",
            divergence.seq, divergence.method, divergence.expected, divergence.actual
        ));
    }
    if let Some(refused) = &report.refused {
        return Some(format!(
            "the replay stopped before command {}, `{}`: {}",
            refused.seq, refused.method, refused.reason
        ));
    }
    if let Some(seq) = report.unanswered {
        return Some(format!(
            "the trace has no answer to command {seq}, so the replay stopped there"
        ));
    }
    if let Some(skipped) = report.skipped.first() {
        return Some(format!(
            "{} commands were not sent, the first `{}`: {}",
            report.skipped.len(),
            skipped.method,
            skipped.reason
        ));
    }
    Some(if report.complete {
        "the trace holds no command".into()
    } else {
        format!(
            "all {} commands were answered as in the trace, which ends before its session did",
            report.replayed
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A test is written where a new project has no `tests` yet, and over nothing.
    #[test]
    fn a_test_is_written_into_a_directory_that_is_not_there() {
        let project = tempfile::tempdir().expect("a directory");
        let file = project.path().join("tests/shop/basket.rs");
        write_new(&file, "// first").expect("the test is written");
        assert!(matches!(
            write_new(&file, "// second"),
            Err(CliError::Usage(_))
        ));
        let written = fs::read_to_string(&file).expect("the test is there");
        assert_eq!(written, "// first");
    }
}
