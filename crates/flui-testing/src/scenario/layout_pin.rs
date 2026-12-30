//! [`Settled::expect_layout`]: the boxes of the elements a held frame shows, against those a file keeps
//! (ADR-0589).

use std::io::ErrorKind;
use std::panic::Location;
use std::path::Path;

use flui_foundation::testing::references::{HoldOutcome, ReferenceRun};
use flui_protocol::layout::{LayoutPin, PinnedElement};

use super::{Connection, Headless, Settled, TestError};

impl<S> Settled<'_, Headless<S>>
where
    Headless<S>: Connection,
{
    /// Expects each element of the frame held where the file at `path` has it, to the pixel. A relative
    /// path starts at the crate under test, whose directory its tests run in. `FLUI_BLESS=1` writes the
    /// file anew where it differs.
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

/// Holds `now` against the file at `path`, or writes it there, and adds what it came to to the run's log.
fn hold(now: &LayoutPin, path: &Path, run: &ReferenceRun) -> Result<(), String> {
    let result = if run.bless {
        bless(now, path)
    } else {
        verify(now, path).map(|()| HoldOutcome::Matches)
    };
    let outcome = result.as_ref().copied().unwrap_or(HoldOutcome::Differs);
    // The log is read elsewhere than in this crate's directory.
    let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
    run.log(outcome, &path);
    result.map(drop)
}

fn verify(now: &LayoutPin, path: &Path) -> Result<(), String> {
    match kept(path)?.shifts_to(now) {
        None => Ok(()),
        Some(shifts) => Err(format!(
            "the layout is not the one of {}: {shifts}\nIf this is meant, run the test with FLUI_BLESS=1 \
             and look at the file's diff",
            path.display()
        )),
    }
}

fn bless(now: &LayoutPin, path: &Path) -> Result<HoldOutcome, String> {
    if kept(path).is_ok_and(|kept| kept == *now) {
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

/// The layout the file at `path` keeps.
fn kept(path: &Path) -> Result<LayoutPin, String> {
    let shown = path.display();
    match std::fs::read_to_string(path) {
        Ok(text) => read(&text).map_err(|why| format!("{shown} is no layout: {why}")),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(format!(
            "{shown} does not exist: run the test with FLUI_BLESS=1 to write it"
        )),
        Err(error) => Err(format!("{shown} cannot be read: {error}")),
    }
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

    use flui_foundation::testing::references::{BLESS, LOG};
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
}
