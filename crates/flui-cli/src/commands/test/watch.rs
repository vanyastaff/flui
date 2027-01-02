//! `flui test --watch`: a save runs the tests it reaches, and takes the place of a run it overtakes.

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use console::style;
use serde_json::json;

use super::own_files::OwnFiles;
use super::programs::Project;
use super::sources::{Change, Sources};
use super::up_to_date::UpToDate;
use super::{Of, Request, RunSummary};
use crate::error::{CliError, CliResult};
use crate::interrupt::{self, Stop};
use crate::keys::KeyReader;
use crate::ui;

/// How long the watch waits for a save before it looks at the keys and for Ctrl-C.
const LOOK: Duration = Duration::from_millis(100);

/// How far behind the tests the system is: in telling of a file they wrote, and in the time it gives
/// the file.
const LAG: Duration = Duration::from_millis(20);

/// How long after a run a file that runs write may still change: a `tee` writes the run's last lines
/// once it ended.
const SETTLE: Duration = Duration::from_secs(1);

/// How many changed files a line names.
const NAMED: usize = 3;

/// What a key asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Key {
    /// `a`: run every test.
    All,
    /// `q`: end the watch.
    Quit,
}

impl Key {
    fn from_byte(byte: u8) -> Option<Self> {
        match byte {
            b'a' => Some(Self::All),
            b'q' => Some(Self::Quit),
            _ => None,
        }
    }
}

/// What a watch does next.
#[derive(Debug)]
enum Next {
    /// Runs what this reaches.
    Changed(Change),
    /// Runs every test, of the project as it is after this.
    All(Change),
    Quit,
}

/// The files and the keys a watch waits for.
#[derive(Debug)]
struct Awaited {
    sources: Sources,
    keys: Option<KeyReader<Key>>,
    own: OwnFiles,
    /// When the last run ended, by the clock of the files.
    ended: SystemTime,
}

impl Awaited {
    fn pressed(&self) -> Option<Key> {
        self.keys.as_ref().and_then(KeyReader::try_recv)
    }

    /// What there is to do after a run.
    ///
    /// # Errors
    ///
    /// [`CliError::Interrupted`] once the user stops the watch, and when it cannot go on.
    fn after_run(&mut self) -> CliResult<Next> {
        let since = Instant::now();
        loop {
            if interrupt::is_set() {
                return Err(CliError::Interrupted);
            }
            match self.pressed() {
                None => {}
                Some(Key::Quit) => return Ok(Next::Quit),
                Some(Key::All) => {
                    self.own.change_by_person(&Change::default());
                    return Ok(Next::All(Change::default()));
                }
            }
            let Some(change) = self.sources.changed(LOOK)? else {
                continue;
            };
            let change = if since.elapsed() < SETTLE {
                let change = self.own.change_after_run(change, self.ended);
                self.tell_own()?;
                change
            } else {
                self.own.change_by_person(&change);
                change
            };
            if !change.is_empty() {
                return Ok(Next::Changed(change));
            }
        }
    }

    /// Waits for the run's end, or until a person overtakes the run, which `stop` then ends. What there
    /// is to do after the run is returned.
    fn during_run(&mut self, has_ended: &AtomicBool, stop: &Stop) -> CliResult<Option<Next>> {
        self.own.start_run();
        let mut left = Change::default();
        loop {
            // What changed last is told a moment later.
            let is_over = has_ended.load(Ordering::SeqCst);
            let wait = if is_over { LAG } else { LOOK };
            let changed = self.sources.changed(wait);
            let is_overtaken = match changed.inspect_err(|_| stop.raise())? {
                Some(change) => self.own.change_in_run(change, &mut left),
                None => false,
            };
            let key = self.pressed();
            if !is_over && (is_overtaken || key.is_some()) {
                stop.raise();
            }
            match key {
                Some(Key::Quit) => return Ok(Some(Next::Quit)),
                Some(Key::All) => {
                    self.own.change_by_person(&Change::default());
                    return Ok(Some(Next::All(left)));
                }
                None if is_overtaken => return Ok(Some(Next::Changed(left))),
                None => {}
            }
            if is_over {
                self.own.end_run(&left);
                return Ok((!left.is_empty()).then_some(Next::Changed(left)));
            }
        }
    }

    /// Tells which changed files start no run, taken for the runs' own.
    fn tell_own(&mut self) -> CliResult<()> {
        let files: Vec<PathBuf> = self.own.take_untold().into_iter().collect();
        if !files.is_empty() {
            ui::emit("test.written", &json!({ "files": texts(&files) }));
            ui::info(format!(
                "Taken for files the tests write: {}\n\
                 A save more than a second after a run counts",
                named(&files)
            ))?;
        }
        Ok(())
    }
}

/// Runs the tests `request` asks for in `directory`, and then those each save reaches, until the user
/// ends it.
///
/// # Errors
///
/// [`CliError::Interrupted`] once the user stops it, a manifest that does not read at the start, and the
/// failure to watch the sources.
pub(super) fn watch(directory: &Path, request: &Request<'_>) -> CliResult<()> {
    // The files first: what is saved from here on is told.
    let mut awaited = Awaited {
        sources: Sources::of(directory)?,
        keys: KeyReader::start(Key::from_byte),
        own: OwnFiles::default(),
        ended: SystemTime::now(),
    };
    let mut project = Project::at(directory.to_owned())?;
    let mut up_to_date = UpToDate::default();
    loop {
        let next = run(directory, &project, request, &mut up_to_date, &mut awaited)?;
        if interrupt::is_set() {
            return Err(CliError::Interrupted);
        }
        let next = if let Some(next) = next {
            next
        } else {
            say_waiting(&mut awaited)?;
            awaited.after_run()?
        };
        let (change, are_all) = match next {
            Next::Quit => return Ok(()),
            Next::All(change) => (change, true),
            Next::Changed(change) => (change, false),
        };
        if are_all {
            up_to_date = UpToDate::default();
        } else {
            say_changed(&change)?;
        }
        up_to_date.take_up(&change);
        if are_all || change.is_of_the_project() {
            match read_again(directory, &mut awaited, &mut up_to_date)? {
                Some(read) => project = read,
                None => return Ok(()),
            }
        }
    }
}

/// The project of `directory` after it changed. One whose manifest does not read is told, and nothing
/// can be built until another save mends it; `None` when the user ends the watch before.
fn read_again(
    directory: &Path,
    awaited: &mut Awaited,
    up_to_date: &mut UpToDate,
) -> CliResult<Option<Project>> {
    loop {
        let read = awaited
            .sources
            .read_again()
            .and_then(|()| Project::at(directory.to_owned()));
        let error = match read {
            Ok(project) => return Ok(Some(project)),
            Err(error) => error,
        };
        let message = crate::format_error_chain(&error);
        ui::error(&message)?;
        ui::emit(
            "error",
            &json!({ "message": message, "code": error.exit_code() }),
        );
        say_waiting(awaited)?;
        loop {
            match awaited.after_run()? {
                Next::Quit => return Ok(None),
                Next::All(_) => {
                    *up_to_date = UpToDate::default();
                    break;
                }
                Next::Changed(change) => {
                    up_to_date.take_up(&change);
                    if change.files.values().any(|saved| saved.is_built) {
                        say_changed(&change)?;
                        break;
                    }
                }
            }
        }
    }
}

/// Runs what `up_to_date` does not hold. What there is to do next is returned if it came meanwhile.
fn run(
    directory: &Path,
    project: &Project,
    request: &Request<'_>,
    up_to_date: &mut UpToDate,
    awaited: &mut Awaited,
) -> CliResult<Option<Next>> {
    /// Tells the other side of a run that this one is over, by a panic too: it would wait for good.
    struct Over<F: Fn()>(F);

    impl<F: Fn()> Drop for Over<F> {
        fn drop(&mut self) {
            (self.0)();
        }
    }

    let stop = Stop::supersedable();
    let has_ended = AtomicBool::new(false);
    let (next, ended) = std::thread::scope(|scope| {
        let watching = scope.spawn(|| {
            let _over = Over(|| {
                if std::thread::panicking() {
                    stop.raise();
                }
            });
            awaited.during_run(&has_ended, &stop)
        });
        let over = Over(|| has_ended.store(true, Ordering::SeqCst));
        let revision = super::revision(directory);
        let of = Of {
            project,
            revision: revision.as_ref(),
            instrumentation: None,
        };
        let ran = request.run(of, &stop, Some(up_to_date));
        // The clock files are stamped by may be a tick behind.
        let ended = SystemTime::now() - LAG;
        drop(over);
        let next = match watching.join() {
            Ok(next) => next?,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        if !stop.is_set() {
            say_ended(&ran)?;
        }
        CliResult::Ok((next, ended))
    })?;
    awaited.ended = ended;
    Ok(next)
}

fn say_ended(ran: &RunSummary) -> CliResult<()> {
    match &ran.end {
        Err(CliError::Interrupted) => {}
        Err(error @ (CliError::NoTestMatches { .. } | CliError::Usage(_))) => ui::error(error)?,
        Err(CliError::TestsNotBuilt) => ui::error("The tests do not build")?,
        Err(_) => ui::error("Tests failed")?,
        Ok(()) if !ran.failed_before.is_empty() => {
            ui::error(format!(
                "Still failing, out of the change's reach\n{}",
                ran.failed_before.join("\n")
            ))?;
        }
        Ok(()) if ran.passed == 0 => ui::info("The change reaches no test")?,
        Ok(()) => ui::success("Tests pass")?,
    }
    Ok(())
}

fn say_waiting(awaited: &mut Awaited) -> CliResult<()> {
    awaited.tell_own()?;
    let packages = awaited.sources.packages();
    ui::emit("test.watch", &json!({ "packages": packages }));
    let of = if packages == 1 { "package" } else { "packages" };
    let keys = if awaited.keys.is_some() {
        "a runs every test, q ends"
    } else {
        "Ctrl-C ends"
    };
    ui::info(format!("Watching {packages} {of}  {}", style(keys).dim()))?;
    Ok(())
}

fn say_changed(change: &Change) -> CliResult<()> {
    let files: Vec<&PathBuf> = change.files.keys().collect();
    ui::emit("test.change", &json!({ "files": texts(&files) }));
    ui::step(format!("Changed: {}", named(&files)))?;
    Ok(())
}

/// The names of `files` as JSON holds them, which need not be Unicode themselves.
fn texts(files: &[impl AsRef<Path>]) -> Vec<Cow<'_, str>> {
    files
        .iter()
        .map(|file| file.as_ref().to_string_lossy())
        .collect()
}

/// The first of `files`, and how many more there are.
fn named(files: &[impl AsRef<Path>]) -> String {
    let first = files.iter().take(NAMED);
    let first: Vec<String> = first
        .map(|file| file.as_ref().display().to_string())
        .collect();
    let first = first.join(", ");
    match files.len().saturating_sub(NAMED) {
        0 => first,
        more => format!("{first} and {more} more"),
    }
}
