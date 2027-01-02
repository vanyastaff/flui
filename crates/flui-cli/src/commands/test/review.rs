//! `flui test --review`: a reader is shown each change that waits, with its numbers and files, and takes
//! it, refuses it or leaves it (ADR-0610). Nobody is asked under CI or without a terminal, and nothing
//! is taken there.

use std::io::{self, BufRead, Read as _, Write};
use std::path::{Path, PathBuf};

use flui_driver::references::{self, Change, Changes, Pending};
use serde_json::json;

use super::programs::Project;
use crate::commands::drive::trace::printable;
use crate::error::{CliError, CliResult, ResultExt};
use crate::ui;

/// What the reader is asked of each change.
const QUESTION: &str = "[a]ccept [r]efuse [s]kip [p]age [q]uit > ";

/// The page a reader asks for, in the directory of the store.
const PAGE: &str = "review.html";

/// What came of a walk.
#[derive(Debug, Default, PartialEq, Eq)]
struct Walked {
    taken: usize,
    refused: usize,
    /// How many wait on.
    left: usize,
}

/// What a reader answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Answer {
    Accept,
    Refuse,
    Skip,
    Quit,
}

/// Shows what waits for the files of `project`, and asks a reader who is there.
///
/// # Errors
///
/// [`CliError::Refused`] while something waits where nobody is asked, or a slot cannot be read, and a
/// store or a terminal that cannot be read.
pub(super) fn review(project: &Project, page: Option<&Path>) -> CliResult<()> {
    let pending = super::pending(project)?;
    pending
        .clear()
        .context("failed to clear the changes no one can take")?;
    let changes = pending
        .changes()
        .context("failed to read the changes that wait")?;
    ui::intro(console::style(" flui test --review ").on_yellow().black())?;
    tell_the_rest(&changes, project.root())?;
    let here = Here::of(project.directory());
    let waiting = &changes.waiting;
    if let Some(file) = page {
        write_page(&pending, &changes, file)
            .with_context(|| format!("failed to write {}", file.display()))?;
        ui::success(format!("Wrote the page to {}", here.name(file)))?;
    }
    let no_prompt_reason = ui::no_prompt_reason();
    let done = if no_prompt_reason.is_some() {
        let mut out = io::stderr().lock();
        list(&pending, waiting, &here, &mut out).context("failed to list them")?;
        None
    } else if waiting.is_empty() {
        None
    } else {
        let (mut input, mut out) = (io::stdin().lock(), io::stderr().lock());
        let walked = walk(&pending, waiting, &here, &mut input, &mut out)
            .context("failed to ask of the changes")?;
        Some(walked.line())
    };
    if let Some(why) = left_undone(waiting.len(), changes.unreadable.len(), no_prompt_reason) {
        if let Some(done) = done {
            ui::info(done)?;
        }
        return Err(CliError::Refused(why));
    }
    ui::outro(done.as_deref().unwrap_or("No change waits"))?;
    Ok(())
}

/// Why a review fails that found so many changes `waiting` and slots `unreadable`: nobody was asked of
/// the first, and no one can be asked of the others.
fn left_undone(
    waiting: usize,
    unreadable: usize,
    no_prompt_reason: Option<ui::NoPromptReason>,
) -> Option<String> {
    let untaken = no_prompt_reason
        .filter(|_| waiting > 0)
        .map(|why| format!("{}, and nothing is taken {why}", counted(waiting)));
    let unread = match unreadable {
        0 => None,
        1 => Some("1 slot of the store cannot be read".to_owned()),
        many => Some(format!("{many} slots of the store cannot be read")),
    };
    match (untaken, unread) {
        (Some(untaken), Some(unread)) => Some(format!("{untaken}; {unread}")),
        (untaken, unread) => untaken.or(unread),
    }
}

/// `1 change waits`, `3 changes wait`.
pub(super) fn counted(changes: usize) -> String {
    match changes {
        1 => "1 change waits".to_owned(),
        many => format!("{many} changes wait"),
    }
}

/// Says what of the store is not shown.
fn tell_the_rest(changes: &Changes, root: &Path) -> CliResult<()> {
    for (slot, why) in &changes.unreadable {
        let slot = ui::path(slot);
        ui::emit("test.unreadable", &json!({ "slot": slot, "reason": why }));
        ui::warning(format!(
            "{} cannot be read as a change: {}. Delete that directory, and run its test again",
            printable(&slot),
            printable(why)
        ))?;
    }
    if changes.is_cut {
        ui::warning("More waits than is looked at at once: these are the first")?;
    }
    if changes.elsewhere > 0 {
        ui::info(format!(
            "{} for files outside {} or in cargo's directory: none is taken from here",
            counted(changes.elsewhere),
            ui::path(root)
        ))?;
    }
    Ok(())
}

/// The directory a reader is in, by which the files below it are named.
struct Here {
    /// As it was given and by its one path: a reference is kept by the second, the store by the first.
    names: Vec<PathBuf>,
}

impl Here {
    fn of(directory: &Path) -> Self {
        let mut names = vec![directory.to_owned()];
        names.extend(std::fs::canonicalize(directory));
        Self { names }
    }

    /// `path` as a terminal here names it.
    fn name(&self, path: &Path) -> String {
        let below = self
            .names
            .iter()
            .find_map(|here| path.strip_prefix(here).ok());
        printable(&ui::path(below.unwrap_or(path)))
    }
}

impl Walked {
    fn line(&self) -> String {
        let Self {
            taken,
            refused,
            left,
        } = self;
        let see = if *taken > 0 {
            ". `git diff --stat` shows what a commit would take"
        } else {
            ""
        };
        format!("{taken} taken, {refused} refused, {left} left{see}")
    }
}

/// Shows each of `changes`, its paths from `here`, and asks nothing.
fn list(
    pending: &Pending,
    changes: &[Change],
    here: &Here,
    out: &mut impl Write,
) -> io::Result<()> {
    for (at, change) in changes.iter().enumerate() {
        let trouble = pending.trouble(change).map(|trouble| trouble.to_string());
        if ui::is_json() {
            ui::emit(
                "test.candidate",
                &json!({
                    "id": change.id(),
                    "kind": change.kind(),
                    "reference": ui::path(change.reference()),
                    "is_new": !change.had_a_reference(),
                    "candidate": ui::path(&change.candidate()),
                    "difference": change.difference().map(|picture| ui::path(&picture)),
                    "summary": change.summary(),
                    "held_by": change
                        .held_by()
                        .map(|(by, age)| json!({ "test": by, "secs_ago": age.map(|age| age.as_secs()) }))
                        .collect::<Vec<_>>(),
                    "trouble": trouble,
                }),
            );
        } else {
            show(changes, at, here, out)?;
            if let Some(trouble) = trouble {
                writeln!(out, "    not to be taken: {}", printable(&trouble))?;
            }
            writeln!(out)?;
        }
    }
    Ok(())
}

/// Shows each of `changes` and does with it what `input` answers. The end of the input leaves the rest.
fn walk(
    pending: &Pending,
    changes: &[Change],
    here: &Here,
    input: &mut impl BufRead,
    out: &mut impl Write,
) -> io::Result<Walked> {
    let mut walked = Walked::default();
    for (at, change) in changes.iter().enumerate() {
        show(changes, at, here, out)?;
        if let Some(trouble) = pending.trouble(change) {
            writeln!(out, "    not to be taken: {}", printable(&trouble))?;
        }
        let answer = ask(input, out, |out| page_in_the_store(pending, here, out))?;
        let reference = here.name(change.reference());
        match answer {
            Answer::Accept => match pending.take(change) {
                Ok(()) => {
                    walked.taken += 1;
                    writeln!(out, "    taken: {reference}")?;
                }
                Err(why) => {
                    walked.left += 1;
                    writeln!(out, "    not taken: {}", printable(&why))?;
                }
            },
            Answer::Refuse => match pending.refuse(change) {
                Ok(()) => {
                    walked.refused += 1;
                    writeln!(out, "    refused: {reference} is as it was")?;
                }
                Err(why) => {
                    walked.left += 1;
                    writeln!(out, "    not refused: {}", printable(&why))?;
                }
            },
            Answer::Skip => walked.left += 1,
            Answer::Quit => {
                walked.left += changes.len() - at;
                writeln!(out)?;
                break;
            }
        }
        writeln!(out)?;
    }
    Ok(walked)
}

/// Writes `changes` to `file` as one HTML page, in a directory it makes where there is none.
fn write_page(pending: &Pending, changes: &Changes, file: &Path) -> io::Result<()> {
    if let Some(directory) = file.parent() {
        std::fs::create_dir_all(directory)?;
    }
    std::fs::write(file, references::page(pending, changes))?;
    ui::emit("test.page", &json!({ "file": ui::path(file) }));
    Ok(())
}

/// Writes what waits now as a page in the directory of the store, and tells its path. One that cannot be
/// written costs the reader the page, not the review.
fn page_in_the_store(pending: &Pending, here: &Here, out: &mut impl Write) -> io::Result<()> {
    let written = || -> io::Result<PathBuf> {
        let page = references::page(pending, &pending.changes()?);
        // Put in place whole: a test program may have left a link of that name.
        let mut staged = tempfile::NamedTempFile::new_in(pending.directory())?;
        staged.write_all(page.as_bytes())?;
        let file = pending.directory().join(PAGE);
        staged.persist(&file)?;
        Ok(file)
    };
    match written() {
        Ok(file) => writeln!(out, "    page        {}", here.name(&file)),
        Err(error) => writeln!(out, "    no page: {}", printable(&error)),
    }
}

/// Asks until `input` answers; `page` writes what waits as a page, and is no answer.
fn ask<W: Write>(
    input: &mut impl BufRead,
    out: &mut W,
    mut page: impl FnMut(&mut W) -> io::Result<()>,
) -> io::Result<Answer> {
    /// No answer is as long, and a line without an end would be kept whole.
    const LONGEST: u64 = 64;

    loop {
        write!(out, "    {QUESTION}")?;
        out.flush()?;
        let mut line = Vec::new();
        input.by_ref().take(LONGEST).read_until(b'\n', &mut line)?;
        if line.is_empty() {
            return Ok(Answer::Quit);
        }
        if line.len() as u64 == LONGEST && !line.ends_with(b"\n") {
            // Its rest is no answer to the next question.
            input.skip_until(b'\n')?;
            continue;
        }
        match line.trim_ascii().to_ascii_lowercase().as_slice() {
            b"a" | b"accept" => return Ok(Answer::Accept),
            b"r" | b"refuse" => return Ok(Answer::Refuse),
            b"s" | b"skip" => return Ok(Answer::Skip),
            b"p" | b"page" => page(out)?,
            b"q" | b"quit" => return Ok(Answer::Quit),
            _ => {}
        }
    }
}

/// Writes what there is to see of the change `at` its place in `changes`.
fn show(changes: &[Change], at: usize, here: &Here, out: &mut impl Write) -> io::Result<()> {
    let change = &changes[at];
    let reference = here.name(change.reference());
    writeln!(
        out,
        "{}/{} {} {reference}",
        at + 1,
        changes.len(),
        printable(&change.kind())
    )?;
    for (by, age) in change.held_by() {
        let left = age.map_or_else(String::new, |age| {
            format!(", left {} ago", references::lasted(age))
        });
        writeln!(out, "    held by     {}{left}", printable(&by))?;
    }
    for line in change.summary().lines() {
        writeln!(out, "    {}", printable(&line))?;
    }
    let before = if change.had_a_reference() {
        reference
    } else {
        "there is none yet".to_owned()
    };
    let after = here.name(&change.candidate());
    writeln!(out, "    before      {before}")?;
    writeln!(out, "    after       {after}")?;
    if let Some(difference) = change.difference() {
        writeln!(out, "    difference  {}", here.name(&difference))?;
    }
    let others = changes
        .iter()
        .filter(|other| other.reference() == change.reference())
        .count()
        - 1;
    if others > 0 {
        writeln!(
            out,
            "    the tests that hold this file do not agree: {others} more of these is for it, and \
             taking one leaves the others out of date"
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::{Duration, SystemTime};

    use flui_driver::testing::references::{ReferenceCase, Scene};

    use super::*;

    /// What the reader is shown, and what came of the answers `typed`.
    fn walked(scene: &Scene, typed: &str) -> (String, Walked) {
        let mut out = Vec::new();
        let directory = scene.file("tests");
        let directory = directory.parent().expect("the workspace");
        let waiting = scene.waiting();
        let pending = scene.pending();
        let walked = walk(
            &pending,
            &waiting,
            &Here::of(directory),
            &mut typed.as_bytes(),
            &mut out,
        );
        let shown = String::from_utf8(out).expect("text");
        (shown, walked.expect("nothing fails"))
    }

    fn read(file: &Path) -> String {
        std::fs::read_to_string(file).expect("the file")
    }

    #[test]
    fn a_reader_takes_refuses_and_skips_what_they_are_shown() {
        let scene = Scene::new();
        let names = ["a.jsonl", "b.jsonl", "c.jsonl"];
        let files = names.map(|name| scene.write(name, "old"));
        for file in &files {
            scene.differs("cart::empty", file, ReferenceCase::MOVED);
        }
        let candidate = scene.waiting()[0].candidate();
        let (shown, came) = walked(&scene, "A\nwhat\n\nrefuse\ns\n");
        let expected = Walked {
            taken: 1,
            refused: 1,
            left: 1,
        };
        assert_eq!(came, expected, "{shown}");
        assert_eq!(
            files.each_ref().map(|file| read(file)),
            ["new", "old", "old"]
        );
        assert_eq!(scene.only().reference(), files[2]);
        for part in [
            "1/3 layout a.jsonl\n    held by     cart::empty in ",
            "\n    it moved 8 down\n    before      a.jsonl\n    after       ",
            &candidate.display().to_string(),
            "difference.png\n",
            "    taken: a.jsonl\n\n2/3 layout b.jsonl\n",
            "    refused: b.jsonl is as it was\n",
        ] {
            assert!(shown.contains(part), "no {part:?} in {shown}");
        }
        // Asked again for what is no answer: of the second change three times.
        assert_eq!(shown.matches(QUESTION).count(), 5, "{shown}");
        let line = "1 taken, 1 refused, 1 left. `git diff --stat` shows what a commit would take";
        assert_eq!(came.line(), line);
    }

    /// A page is no answer: the change it was asked at is asked of again. A link a test left in its place
    /// is replaced, not written through.
    #[test]
    fn a_reader_asks_for_the_page_and_is_asked_again() {
        let scene = Scene::new();
        scene.differs("a", &scene.write("a.jsonl", "old"), ReferenceCase::MOVED);
        let own = scene.write("own.txt", "own");
        let page = scene.pending().directory().join(PAGE);
        #[cfg(unix)]
        std::os::unix::fs::symlink(&own, &page).expect("a link");
        let (shown, came) = walked(&scene, "p\npage\na\n");
        assert_eq!((came.taken, came.left), (1, 0), "{shown}");
        let told = format!("    page        {}\n", ui::path(&page));
        assert_eq!(shown.matches(&told).count(), 2, "{shown}");
        assert_eq!(shown.matches(QUESTION).count(), 3, "{shown}");
        assert!(read(&page).contains("<h2>a.jsonl</h2>"));
        assert_eq!(read(&own), "own");
        std::fs::remove_file(&page).expect("removed");
        std::fs::create_dir(&page).expect("a directory in its place");
        scene.differs("a", &scene.write("a.jsonl", "old"), ReferenceCase::MOVED);
        let (shown, came) = walked(&scene, "p\na\n");
        assert!(shown.contains("    no page: "), "{shown}");
        assert_eq!(came.taken, 1);
    }

    #[test]
    fn a_reader_who_quits_or_is_gone_leaves_the_rest() {
        for typed in ["q\n", "", "quit\na\n"] {
            let scene = Scene::new();
            let file = scene.write("a.jsonl", "old");
            scene.differs("a", &file, ReferenceCase::MOVED);
            scene.differs("b", &scene.write("b.jsonl", "old"), ReferenceCase::MOVED);
            let (_, came) = walked(&scene, typed);
            assert_eq!((came.taken, came.left), (0, 2), "{typed:?}");
            assert_eq!(scene.waiting().len(), 2);
            assert_eq!(read(&file), "old");
        }
        // The end of a long line is no answer of its own.
        let scene = Scene::new();
        scene.differs("a", &scene.write("a.jsonl", "old"), ReferenceCase::MOVED);
        let (_, came) = walked(&scene, &format!("{}a\n", "x".repeat(64)));
        assert_eq!(came.taken, 0);
    }

    #[test]
    fn a_change_out_of_date_is_said_to_be_before_and_after_the_answer() {
        let scene = Scene::new();
        let file = scene.write("a.jsonl", "old");
        scene.differs("a", &file, ReferenceCase::MOVED);
        std::fs::write(&file, "own").expect("edited");
        let (shown, came) = walked(&scene, "a\n");
        assert_eq!((came.taken, came.left), (0, 1));
        assert_eq!(shown.matches("run the test again").count(), 2, "{shown}");
        assert_eq!(read(&file), "own");
        assert_eq!(scene.waiting().len(), 1);
    }

    /// A test's words are text on the terminal, whatever is in them, and are all shown.
    #[test]
    fn a_summary_does_nothing_to_the_terminal_and_is_whole() {
        let scene = Scene::new();
        let long = format!(
            "first\u{1b}[2J\r\u{202e}\n{}last",
            "button moved\n".repeat(300)
        );
        let drawn = ReferenceCase {
            summary: &long,
            ..ReferenceCase::MOVED
        };
        scene.differs("a", &scene.write("a.jsonl", "old"), drawn);
        let (shown, _) = walked(&scene, "s\n");
        let is_plain = |c: char| c == '\n' || !(c.is_control() || c == '\u{202e}');
        assert!(shown.chars().all(is_plain), "{shown:?}");
        assert!(shown.contains("first\\u{1b}[2J\\r\\u{202e}\n"), "{shown}");
        assert_eq!(shown.matches("    button moved\n").count(), 300);
        assert!(shown.contains("    last\n"));
    }

    #[test]
    fn tests_that_do_not_agree_are_said_not_to() {
        let scene = Scene::new();
        let file = scene.write("a.jsonl", "old");
        scene.differs("wide", &file, ReferenceCase::MOVED);
        let narrow = ReferenceCase {
            now: "narrower",
            ..ReferenceCase::MOVED
        };
        scene.differs("narrow", &file, narrow);
        let (shown, came) = walked(&scene, "a\na\n");
        assert_eq!(shown.matches("do not agree").count(), 2, "{shown}");
        assert_eq!((came.taken, came.left), (1, 1), "{shown}");
        assert!(shown.contains("not taken: "), "{shown}");
    }

    /// Where nobody is asked the same is shown, and nothing is done.
    #[test]
    fn a_list_shows_what_a_walk_does_and_takes_nothing() {
        let scene = Scene::new();
        let file = scene.write("a.jsonl", "old");
        scene.differs("a", &file, ReferenceCase::MOVED);
        std::fs::write(&file, "own").expect("edited");
        let mut out = Vec::new();
        let root = file.parent().expect("the workspace");
        list(
            &scene.pending(),
            &scene.waiting(),
            &Here::of(root),
            &mut out,
        )
        .expect("listed");
        let shown = String::from_utf8(out).expect("text");
        for part in ["1/1 layout a.jsonl", "it moved 8 down", "not to be taken: "] {
            assert!(shown.contains(part), "no {part:?} in {shown}");
        }
        assert!(!shown.contains(QUESTION));
        assert_eq!(read(&file), "own");
        assert_eq!(scene.waiting().len(), 1);
    }

    /// A person who knows that a test is gone refuses what it left, so they are told how old that is.
    #[test]
    fn a_reader_is_told_how_old_a_change_is() {
        let scene = Scene::new();
        scene.differs("gone", &scene.write("a.jsonl", "old"), ReferenceCase::MOVED);
        let slot = scene.only().candidate().with_file_name("change");
        let two_days_ago = SystemTime::now() - Duration::from_hours(49);
        std::fs::File::options()
            .write(true)
            .open(slot)
            .and_then(|record| record.set_modified(two_days_ago))
            .expect("the record is older");
        let (shown, _) = walked(&scene, "s\n");
        assert!(shown.contains(", left 2 days ago\n"), "{shown}");
        for (secs, said) in [
            (59, "less than a minute"),
            (60, "1 minute"),
            (7199, "1 hour"),
            (86_400, "1 day"),
        ] {
            assert_eq!(references::lasted(Duration::from_secs(secs)), said);
        }
    }

    /// What cannot be read is no change: it is counted by its own words, whether anyone is asked or not.
    #[test]
    fn a_slot_that_cannot_be_read_fails_a_review_that_asks_too() {
        let ci = Some(ui::NoPromptReason::Ci);
        assert_eq!(left_undone(3, 0, None), None);
        assert_eq!(left_undone(0, 0, ci), None);
        let unread = Some("2 slots of the store cannot be read".to_owned());
        assert_eq!(left_undone(3, 2, None), unread);
        assert_eq!(left_undone(0, 2, ci), unread);
        let both = left_undone(1, 1, ci).expect("both");
        assert!(both.starts_with("1 change waits, and nothing is taken under CI"));
        assert!(
            both.ends_with("; 1 slot of the store cannot be read"),
            "{both}"
        );
    }

    /// A reference is kept by its one path, whatever way the reader came to the directory.
    #[cfg(unix)]
    #[test]
    fn a_reader_who_came_through_a_link_is_shown_the_names_from_there() {
        let scene = Scene::new();
        let file = scene.write("a.jsonl", "old");
        let link = scene.file("link");
        std::os::unix::fs::symlink(file.parent().expect("the workspace"), &link).expect("a link");
        assert_eq!(Here::of(&link).name(&file), "a.jsonl");
        assert_eq!(Here::of(&link).name(&link.join("b.png")), "b.png");
    }
}
