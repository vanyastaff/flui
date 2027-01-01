//! [`StillFrame::expect_layout`]: the boxes of the elements a held frame shows, against those a
//! file keeps (ADR-0589).

use std::io::ErrorKind;
use std::panic::Location;
use std::path::Path;

use flui_foundation::testing::references::{Candidate, HoldOutcome, ReferenceRun};
use flui_protocol::layout::{LayoutPin, PinnedElement};

use super::{Connection, Headless, StillFrame, TestError};

impl<S> StillFrame<'_, Headless<S>>
where
    Headless<S>: Connection,
{
    /// Expects each element of the frame held where the file at `path` has it, to the pixel. A relative
    /// path starts at the crate under test, whose directory its tests run in. `FLUI_BLESS=1` writes the
    /// file anew where it differs, and `flui test --review` shows what a run found to differ and writes it alone.
    ///
    /// The file is a line of JSON for each element of the semantics tree: how deep it stands, its role,
    /// name and identifier, and its box. Colours and fonts are not in it, and the headless host shapes
    /// text with the fonts it brings, so it reads the same on every system.
    ///
    /// ```no_run
    /// use flui_testing::scenario::Tester;
    /// use flui_widgets::{Center, RawButton, Text};
    ///
    /// let mut t = Tester::mount(Center::new().child(RawButton::new(Text::new("Save")).on_pressed(|_| {})));
    /// t.settle().expect_layout("tests/layouts/save.jsonl");
    /// t.finish();
    /// ```
    ///
    /// # Panics
    ///
    /// As [`Self::try_expect_layout`] fails.
    #[track_caller]
    pub fn expect_layout(&mut self, path: impl AsRef<Path>) {
        let result = self.held_to(path.as_ref(), &ReferenceRun::from_env(), Location::caller());
        self.held_mut().raised(result);
    }

    /// Expects each element of the frame held where the file at `path` has it, to the pixel.
    ///
    /// # Errors
    ///
    /// [`TestError::Layout`] with what moved and by how much, those that moved alike as one; or where the
    /// file is missing, is no layout or cannot be written, or the window shows more elements than one
    /// read of it answers.
    #[track_caller]
    pub fn try_expect_layout(&mut self, path: impl AsRef<Path>) -> Result<(), TestError> {
        self.held_to(path.as_ref(), &ReferenceRun::from_env(), Location::caller())
    }

    fn held_to(
        &mut self,
        path: &Path,
        run: &ReferenceRun,
        caller: &'static Location<'static>,
    ) -> Result<(), TestError> {
        let tester = self.held_mut();
        let (step, _running) = tester.begin("expect_layout", caller);
        let tree = tester.tree_in(&step)?;
        let held = LayoutPin::of(&tree)
            .ok_or_else(|| {
                "the window shows more elements than one read answers, or none".to_owned()
            })
            .and_then(|now| hold(&now, path, run));
        held.map_err(|reason| TestError::Layout {
            reason,
            diagnosis: Box::new(tester.diagnosis(&step, Vec::new(), Vec::new())),
        })
    }
}

/// Holds `now` against the file at `path`, or writes it there, and adds what it came to to the run's
/// log. What differs waits for a reader, where the run has a place for it.
fn hold(now: &LayoutPin, path: &Path, run: &ReferenceRun) -> Result<(), String> {
    // The log, and what waits, are read elsewhere than in this crate's directory.
    let whole = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    if run.bless {
        let result = bless(now, path);
        let outcome = result.as_ref().copied().unwrap_or(HoldOutcome::Differs);
        run.settled(outcome, &whole);
        return result.map(drop);
    }
    let shown = path.display();
    let kept = kept(path);
    let (before, why, summary) = match &kept {
        Err(why) => {
            run.settled(HoldOutcome::Differs, &whole);
            return Err(why.clone());
        }
        Ok(None) => (
            None,
            format!("{shown} does not exist: run the test with FLUI_BLESS=1 to write it"),
            format!("there is no file yet: {} elements", now.elements().len()),
        ),
        Ok(Some((file, Err(why)))) => {
            let why = format!("{shown} is no layout: {why}");
            (Some(&file[..]), why.clone(), why)
        }
        Ok(Some((file, Ok(kept)))) => {
            let Some(shifts) = kept.shifts_to(now) else {
                run.settled(HoldOutcome::Matches, &whole);
                return Ok(());
            };
            let why = format!(
                "the layout is not the one of {shown}: {shifts}\nIf this is meant, run the test with \
                 FLUI_BLESS=1 and look at the file's diff"
            );
            (Some(&file[..]), why, shifts.to_string())
        }
    };
    let waits = run.differs(&Candidate {
        kind: "layout",
        reference: &whole,
        before,
        bytes: written(now).as_bytes(),
        difference: None,
        summary: summary.trim(),
        depends_on: &[],
    });
    Err(match waits {
        Some(waits) => format!("{why}\n{waits}"),
        None => why,
    })
}

fn bless(now: &LayoutPin, path: &Path) -> Result<HoldOutcome, String> {
    if let Ok(Some((_, Ok(kept)))) = kept(path)
        && kept == *now
    {
        return Ok(HoldOutcome::Unchanged);
    }
    if let Some(directory) = path.parent() {
        std::fs::create_dir_all(directory)
            .map_err(|error| format!("{} cannot be made: {error}", directory.display()))?;
    }
    std::fs::write(path, written(now))
        .map_err(|error| format!("{} cannot be written: {error}", path.display()))?;
    Ok(HoldOutcome::Blessed)
}

/// A file as it is, and the layout it keeps, or why it keeps none.
type Kept = (Vec<u8>, Result<LayoutPin, String>);

/// What is at `path`; `None` where there is no file.
fn kept(path: &Path) -> Result<Option<Kept>, String> {
    let file = match std::fs::read(path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
    };
    let layout = std::str::from_utf8(&file)
        .map_err(|error| error.to_string())
        .and_then(read);
    Ok(Some((file, layout)))
}

/// `pin` as a line for each element.
fn written(pin: &LayoutPin) -> String {
    pin.elements()
        .iter()
        .map(|element| {
            let mut line = serde_json::to_string(element)
                .expect("BUG: an element is text and numbers, which JSON writes");
            line.push('\n');
            line
        })
        .collect::<String>()
}

fn read(text: &str) -> Result<LayoutPin, String> {
    let elements = (text.lines().enumerate())
        .map(|(line, text)| {
            serde_json::from_str::<PinnedElement>(text)
                .map_err(|error| format!("line {}: {error}", line + 1))
        })
        .collect::<Result<Vec<PinnedElement>, String>>()?;
    LayoutPin::from_elements(elements).ok_or_else(|| {
        "an element stands deeper than the one before it can hold or has a box no window has, or \
         there is none"
            .to_owned()
    })
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use flui_foundation::testing::references::{BLESS, LOG, PENDING};
    use flui_painting::Alignment;
    use flui_widgets::{Align, Padding, RawButton, Text};

    use super::*;
    use crate::scenario::Tester;

    fn pin(lines: &str) -> LayoutPin {
        read(lines).expect("a layout")
    }

    /// A run that blesses or not, whose log is `log`.
    fn run_with(blessing: bool, log: &Path) -> ReferenceRun {
        ReferenceRun::from_vars(|name| match name {
            BLESS => blessing.then(|| OsString::from("1")),
            LOG => Some(log.into()),
            _ => None,
        })
    }

    /// Writing is the only thing a blessing run does that another does not, and it leaves a file that is
    /// equal as it is, whatever its spelling.
    #[test]
    fn a_blessing_run_writes_what_differs_alone() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = directory.path().join("layouts/save.jsonl");
        let log = directory.path().join("log");
        let run = |blessing| run_with(blessing, &log);
        let first = pin(r#"{"depth":0,"role":"window","at":[0,0,80,60]}"#);
        let second = pin(r#"{"depth":0,"role":"window","at":[0,0,80,64]}"#);
        let missing = hold(&first, &path, &run(false)).expect_err("no file yet");
        assert!(missing.contains("FLUI_BLESS=1"), "{missing}");
        hold(&first, &path, &run(true)).expect("written");
        hold(&first, &path, &run(false)).expect("equal");
        let moved = hold(&second, &path, &run(false)).expect_err("a taller window");
        assert!(moved.contains("height +4 (60 -> 64): window"), "{moved}");
        let spaced = "{ \"depth\": 0, \"role\": \"window\", \"at\": [0, 0, 80, 60] }\n";
        std::fs::write(&path, spaced).expect("written by hand");
        hold(&first, &path, &run(true)).expect("equal");
        assert_eq!(std::fs::read_to_string(&path).expect("a file"), spaced);
        hold(&second, &path, &run(true)).expect("written");
        hold(&second, &path, &run(false)).expect("equal");
        std::fs::write(&path, "{}\n").expect("written by hand");
        let broken = hold(&first, &path, &run(false)).expect_err("no element");
        assert!(broken.contains("is no layout: line 1: "), "{broken}");
        std::fs::write(&path, "").expect("written by hand");
        let empty = hold(&first, &path, &run(false)).expect_err("an empty file");
        assert!(empty.contains("is no layout: "), "{empty}");

        let log = std::fs::read_to_string(&log).expect("a log");
        let words: Vec<&str> = (log.lines().filter_map(|line| line.split_once('\t')))
            .map(|(word, _)| word)
            .collect();
        let expected = "differs blessed matches differs unchanged blessed matches differs differs";
        assert_eq!(words.join(" "), expected);
    }

    /// A screen that is not as its file fails with what moved, the file and how to write it anew.
    #[test]
    fn a_failure_says_what_moved() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = directory.path().join("save.jsonl");
        let held = |padding: f64, blessing: bool| {
            let run = run_with(blessing, &directory.path().join("log"));
            let save = RawButton::new(Text::new("Save")).on_pressed(|_| {});
            let screen = Align::new(Alignment::TOP_LEFT).child(Padding::all(padding).child(save));
            let mut t = Tester::mount(screen);
            let result = t.settle().held_to(&path, &run, Location::caller());
            t.finish();
            result
        };
        held(8.0, true).expect("written");
        held(8.0, false).expect("the same screen");
        let error = held(12.0, false).expect_err("a wider padding");
        assert!(matches!(error, TestError::Layout { .. }), "{error}");
        let text = error.to_string();
        let by = "down from the edge around +4 (8 -> 12): button \"Save\"";
        for part in ["save.jsonl", by, "FLUI_BLESS=1"] {
            assert!(text.contains(part), "no {part:?} in {text}");
        }
    }

    /// What waits for a reader is the file a bless writes: of the first layout, one that moved and one
    /// whose file is broken. It waits no more once the screen is as its file.
    #[test]
    fn a_layout_that_differs_leaves_the_file_a_bless_writes() {
        let directory = tempfile::tempdir().expect("a directory");
        let path = directory.path().join("layouts/save.jsonl");
        let store = directory.path().join("pending");
        let run = ReferenceRun::from_vars(|name| (name == PENDING).then(|| store.clone().into()));
        let blessing = run_with(true, &directory.path().join("log"));
        let first = pin(r#"{"depth":0,"role":"window","at":[0,0,80,60]}"#);
        let second = pin(r#"{"depth":0,"role":"window","at":[0,0,80,64]}"#);
        let waiting = || {
            let entries = |directory: &Path| {
                let entries = std::fs::read_dir(directory).into_iter().flatten();
                entries.map(|entry| entry.expect("an entry").path())
            };
            entries(&store)
                .flat_map(|of| entries(&of).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        };
        for (now, numbers) in [
            (&first, "there is no file yet"),
            (&second, "height +4 (60 -> 64): window"),
            (&first, "is no layout: "),
        ] {
            if numbers.starts_with("is no layout") {
                std::fs::write(&path, [0xff]).expect("written by hand");
            }
            let why = hold(now, &path, &run).expect_err("it is not as its file");
            assert!(why.contains("flui test --review"), "{why}");
            let slots = waiting();
            assert_eq!(slots.len(), 1, "{slots:?}");
            let candidate = slots[0].join("candidate.jsonl");
            let candidate = std::fs::read(candidate).expect("a candidate");
            let summary = std::fs::read_to_string(slots[0].join("summary.txt"));
            let summary = summary.expect("the numbers");
            assert!(summary.contains(numbers), "{summary}");
            hold(now, &path, &blessing).expect("written");
            assert_eq!(candidate, std::fs::read(&path).expect("the file"));
            hold(now, &path, &run).expect("equal");
            assert_eq!(waiting(), [] as [std::path::PathBuf; 0]);
        }
    }
}
