//! The scenario app's form filled in by ear: a screen reader runs with nobody listening, and the
//! test reads what it says from the log it writes. Orca (`orca`) and NVDA (`nvda`) each speak the
//! same scenario.
//!
//! The words a step expects are the application's own and the few every reader says ("blank",
//! "selected", "pressed"); what a reader has its own word for is in its [`Words`]. How a role is
//! named changes from one version to the next, so no step expects one.

use crate::hold::hold_for;
use flui_foundation::testing::try_eventually;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use flui_driver::Driver;

use crate::scenarios::press_keys;

/// How long a reader may take to say something, and to take in what happened.
const PATIENCE: Duration = Duration::from_secs(60);

/// How long a reader writes nothing once it has nothing left to do.
const QUIET: Duration = Duration::from_millis(300);

/// What a reader says of a field that hides what it holds.
pub struct Words {
    /// Said of the field.
    pub hides: &'static str,
    /// Said for each character typed into it.
    pub typed: &'static str,
    /// Said of a character in it that the caret passes or that is erased.
    pub erased: &'static str,
}

/// A screen reader that runs.
pub trait ScreenReader {
    const WORDS: Words;

    /// Whether it says that the last character of a line is erased. A position at the end of a line
    /// that gets shorter is lost to a reader that took it before the edit (docs/gaps.md,
    /// "Accessibility bridge fidelity").
    const HEARS_THE_LAST_CHARACTER_GO: bool;

    /// The log it writes what it says to, as it says it.
    fn log(&self) -> PathBuf;

    /// What it says in `lines`, whole lines of its log, one utterance an item.
    fn utterances(lines: &str) -> Vec<String>;

    /// How it ended, once it has.
    fn ended(&mut self) -> Option<String>;
}

/// A person's ear to a reader: each thing is heard once.
pub struct Ear<R> {
    reader: R,
    log: PathBuf,
    /// How much of the log was heard.
    heard: usize,
}

impl<R: ScreenReader> Ear<R> {
    pub fn new(reader: R) -> Self {
        Self {
            log: reader.log(),
            reader,
            heard: 0,
        }
    }

    /// The words said past byte `from` of the log, and where its last whole line ends.
    fn said_since(&self, from: usize) -> (String, usize) {
        let log = std::fs::read(&self.log).unwrap_or_default();
        let end = log
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map_or(from, |last| last + 1);
        let fresh = String::from_utf8_lossy(log.get(from..end).unwrap_or_default());
        let said = R::utterances(&fresh)
            .iter()
            .flat_map(|utterance| words(utterance))
            .collect::<Vec<String>>()
            .join(" ");
        (said, end)
    }

    /// The first lines the reader wrote past byte `from` of its log.
    fn written_since(&self, from: usize) -> String {
        /// What a key takes at the most; the rest is of the time waited in vain.
        const LINES: usize = 200;
        let log = std::fs::read(&self.log).unwrap_or_default();
        String::from_utf8_lossy(log.get(from..).unwrap_or_default())
            .lines()
            .take(LINES)
            .collect::<Vec<&str>>()
            .join("\n")
    }

    /// Waits until the reader has nothing left to do, which its log shows by standing still, as a
    /// person hears it out before the next key. A key that finds it still taking in the window's
    /// activation moves its focus without a word.
    fn settles(&self) {
        let written = || std::fs::metadata(&self.log).map_or(0, |log| log.len());
        let deadline = Instant::now() + PATIENCE;
        let mut before = written();
        loop {
            hold_for(QUIET);
            let now = written();
            if now == before {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "the screen reader is still at work"
            );
            before = now;
        }
    }

    /// Waits until the reader has said the words of `expected` in their order, others among
    /// them, after what the last call heard.
    pub fn hears(&mut self, step: &str, expected: &str) {
        let expected = words(expected).collect::<Vec<String>>();
        let heard = try_eventually(PATIENCE, || {
            let (said, _) = self.said_since(self.heard);
            let mut heard = said.split(' ');
            if expected
                .iter()
                .all(|word| heard.any(|candidate| candidate == word))
            {
                return Some(());
            }
            let ended = self.reader.ended();
            assert!(
                ended.is_none(),
                "{step}: the screen reader ended: {ended:?}"
            );
            None
        });
        if let Err(late) = heard {
            let (said, _) = self.said_since(self.heard);
            panic!(
                "{step}: the screen reader is to say {expected:?}, and said {said:?}: {late}; it \
                 wrote:\n{}",
                self.written_since(self.heard)
            );
        }
        self.settles();
        let (said, end) = self.said_since(self.heard);
        eprintln!("{step}: {said:?}");
        self.heard = end;
    }
}

/// The words of `text`, in lower case and without the punctuation around them: both are the
/// reader's own.
fn words(text: &str) -> impl Iterator<Item = String> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| c.is_ascii_punctuation())
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
}

/// A person who hears the scenario app's form and never sees it fills it in and sends it: what
/// each step says names where they are, reads back what they typed and moved over, and keeps the
/// PIN to itself. The form's window holds the keyboard already, its first field the focus.
pub fn fill_in_the_form<R: ScreenReader>(driver: &mut Driver, ear: &mut Ear<R>) {
    let Words {
        hides,
        typed,
        erased,
    } = R::WORDS;
    let mut step = |keys: &[&str], expected: &str| {
        press_keys(driver, keys);
        ear.hears(&keys.join(" "), expected);
        ear.heard
    };

    // A field of one line.
    step(&["A", "d", "a"], "a d a");
    step(&["ArrowLeft"], "a");
    step(&["Shift+Home"], "ad selected");
    step(&["ArrowRight"], "unselected");
    step(&["Backspace"], "d");

    // A field that hides what it holds.
    let pin = step(&["Tab"], &format!("pin {hides}"));
    step(&["7"], typed);
    step(&["3"], typed);
    if !R::HEARS_THE_LAST_CHARACTER_GO {
        step(&["ArrowLeft"], erased);
    }
    let past_pin = step(&["Backspace"], erased);

    // A field of many lines, read a line at a time.
    step(&["Tab"], "message");
    step(&["o", "n", "e"], "o n e");
    step(&["Enter"], "");
    step(&["t", "w", "o"], "t w o");
    step(&["Enter"], "");
    step(&["Enter"], "");
    step(&["t", "e", "n"], "t e n");
    step(&["ArrowUp"], "blank");
    step(&["ArrowUp"], "two");
    step(&["Shift+ArrowUp"], "selected");
    step(&["Control+Home"], "one");
    step(&["Control+Shift+ArrowRight"], "one selected");
    step(&["Control+a"], "selected");

    // The controls, by name and state, and the line that says the form is sent.
    step(&["Tab"], "updates not pressed");
    step(&[" "], "pressed");
    step(&["Tab"], "volume 30");
    step(&["ArrowRight"], "40");
    step(&["Tab"], "send");
    step(&[" "], "message sent");
    step(&["Shift+Tab"], "volume 40");

    let (said, _) = ear.said_since(pin);
    let (after, _) = ear.said_since(past_pin);
    let secret = said
        .strip_suffix(after.as_str())
        .expect("the same log, read on");
    assert!(
        !secret.contains(['7', '3']),
        "the screen reader spoke the PIN's digits: {secret:?}"
    );
}
