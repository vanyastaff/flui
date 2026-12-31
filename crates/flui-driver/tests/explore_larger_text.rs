//! `Explore::at_larger_text`: what breaks once a user makes the text of the system larger, found as the
//! exploration comes by each screen, with the way to it.

use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;

use flui_driver::explore::{Defect, Exploration, Explore, Step, Violation};
use flui_driver::protocol::audit::AuditRule;
use flui_driver::trace::CodegenOptions;
use flui_driver::{Driver, Launch, TextScale};
use flui_view::prelude::*;
use flui_view::{Signal, StatefulView, ViewState};
use flui_widgets::prelude::MediaQuery;
use flui_widgets::{Column, RawButton, SizedBox, Text};

/// What is wrong with [`Notes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Wrong {
    Nothing,
    /// The line of the note has no room for text of twice its size.
    Tight,
    /// So has the line of the list, and that of the note has none for the text as it is.
    Tighter,
    /// The note panics as it is built with larger text.
    Panics,
    /// The list keeps to the layout of larger text once it had some, and a button of that panics.
    Remembers,
    /// The list keeps so to a layout that has no room for its text as it is, and a button with no name.
    Shrinks,
}

/// A list, and a note behind a button of it.
#[derive(Clone, StatefulView)]
pub(crate) struct Notes(Wrong);

pub(crate) struct NotesState {
    open: Signal<bool>,
    /// Whether it had larger text once.
    compact: Rc<Cell<bool>>,
}

impl StatefulView for Notes {
    type State = NotesState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> NotesState {
        NotesState {
            open: ctx.signal(false),
            compact: Rc::default(),
        }
    }
}

/// A line of text in a box `high`.
fn line(high: f64) -> SizedBox {
    SizedBox::new(300.0, high).child(Text::new("Save"))
}

impl ViewState<Notes> for NotesState {
    fn build(&self, view: &Notes, ctx: &dyn BuildContext) -> impl IntoView {
        let (wrong, open) = (view.0, self.open);
        let sizing = MediaQuery::text_sizing_of(ctx);
        let is_larger = sizing.is_some_and(|own| own.at_most(1.5).is_ok_and(|most| most != own));
        if is_larger {
            self.compact.set(true);
        }
        let is_open = open.get(ctx);
        let turn = RawButton::new(Text::new("Turn"))
            .identifier(if is_open { "back" } else { "open" })
            .on_pressed(move |ctx| open.update(ctx, |open| *open = !*open));
        if is_open {
            assert!(!(wrong == Wrong::Panics && is_larger), "no room");
            let high = match wrong {
                Wrong::Tight => 25.0,
                Wrong::Tighter => 10.0,
                _ => 80.0,
            };
            return Column::new((line(high), turn)).boxed();
        }
        let line = line(match wrong {
            Wrong::Tighter => 25.0,
            Wrong::Shrinks if self.compact.get() => 10.0,
            _ => 80.0,
        });
        let is_compact = wrong == Wrong::Remembers && self.compact.get();
        let more = if wrong == Wrong::Shrinks && self.compact.get() {
            RawButton::new(SizedBox::new(48.0, 48.0))
                .on_pressed(|_| {})
                .boxed()
        } else if is_compact {
            RawButton::new(Text::new("More"))
                .identifier("more")
                .on_pressed(|_| -> () { panic!("nothing is more") })
                .boxed()
        } else {
            SizedBox::shrink().boxed()
        };
        Column::new((line, turn, more)).boxed()
    }
}

/// The notes with nothing wrong, for the test written of a failure.
pub(crate) fn mended() -> Notes {
    Notes(Wrong::Nothing)
}

fn notes<'a>(wrong: Wrong) -> Explore<'a> {
    Explore::new(move || Driver::launch(Launch::headless(move || Notes(wrong))))
        .steps(20)
        .audits([AuditRule::ContentOverflow, AuditRule::TextCut])
}

fn explored(wrong: Wrong) -> Exploration {
    let explored = notes(wrong).at_larger_text(TextScale::DOUBLE).run();
    let explored = explored.expect("the notes are explored");
    println!("{explored}");
    explored
}

fn told(steps: &[Step]) -> Vec<String> {
    steps.iter().map(ToString::to_string).collect()
}

fn one(explored: &Exploration) -> &Defect {
    let [defect] = explored.defects.as_slice() else {
        panic!("one defect: {explored}");
    };
    assert!(defect.is_seen_again, "{explored}");
    defect
}

const LARGER: &str = "set the text to 2 times its size";

/// Each different screen is laid out with larger text once. What only that shows ends its way in the step
/// that sets the size; it is no failure, and nothing is told of an app that has the room or was not
/// asked.
#[test]
fn what_larger_text_breaks_is_told_with_the_way_to_it() {
    let tight = explored(Wrong::Tight);
    let defect = one(&tight);
    assert_eq!(told(&defect.steps), ["tap element #open", LARGER]);
    assert_eq!(defect.text_scale, Some(TextScale::DOUBLE));
    let audits = &tight.audits_at_larger_text;
    assert_eq!((audits.answered, audits.unanswered), (2, 0), "{tight}");
    assert!(tight.audits.answered > 2, "{tight}");
    assert!(tight.is_clean(), "{tight}");

    let roomy = explored(Wrong::Nothing);
    assert_eq!(roomy.defects, [], "{roomy}");
    assert_eq!(roomy.audits_at_larger_text.answered, 2, "{roomy}");
    let unasked = notes(Wrong::Tight).run().expect("explored");
    assert_eq!(unasked.defects, [], "{unasked}");
    assert_eq!(unasked.audits_at_larger_text.answered, 0, "{unasked}");
}

/// The list breaks with larger text alone and is come by first; the note breaks as it is. That is one
/// defect of the app as it is, however much shorter the other way.
#[test]
fn what_the_app_shows_as_it_is_is_told_as_that() {
    let tighter = explored(Wrong::Tighter);
    let defect = one(&tighter);
    assert_eq!(defect.text_scale, None, "{tighter}");
    assert_eq!(told(&defect.steps), ["tap element #open"], "{tighter}");
}

/// A panic that needs larger text is a failure with that step in its way, and the test written of it sets
/// the size too. `FLUI_OVERWRITE=1` restates the kept one, which the crate compiles and runs.
#[test]
fn a_failure_with_larger_text_is_found() {
    let panics = explored(Wrong::Panics);
    let [found] = panics.found.as_slice() else {
        panic!("one failure: {panics}");
    };
    assert_eq!(told(&found.steps), ["tap element #open", LARGER]);
    assert_eq!((found.again.failed, found.again.runs), (3, 3), "{panics}");
    assert!(matches!(found.violation, Violation::Failed { .. }));
    let launch = "Launch::headless(crate::explore_larger_text::mended)";
    let options = CodegenOptions::new("a_note_has_room_for_larger_text", launch);
    let written = found.to_test(&options).expect("a test");
    let kept = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/explore_generated_larger_text.rs");
    if std::env::var_os("FLUI_OVERWRITE").is_some() {
        std::fs::write(&kept, &written).expect("the kept test is written");
    }
    let held = std::fs::read_to_string(&kept).expect("the kept test");
    assert_eq!(written, held, "run this test with FLUI_OVERWRITE=1");
}

/// An app that is another one after it was shown with larger text is reached by way of that: without the step
/// in the way there would be no button to press.
#[test]
fn what_the_larger_text_leaves_behind_is_part_of_the_way() {
    let remembers = explored(Wrong::Remembers);
    let [found] = remembers.found.as_slice() else {
        panic!("one failure: {remembers}");
    };
    let steps = told(&found.steps);
    assert_eq!(steps, [LARGER, "tap element #more"], "{remembers}");
}

const OWN: &str = "set the text to its own size";

/// What the app shows as it is once it had larger text is a defect of the app as it is, and the way to it gives
/// the text back: with the text left large the same words are said of another screen.
#[test]
fn what_stays_wrong_after_larger_text_is_told_of_the_app_as_it_is() {
    let shrinks = explored(Wrong::Shrinks);
    let defect = one(&shrinks);
    assert_eq!(defect.text_scale, None, "{shrinks}");
    let steps = told(&defect.steps);
    assert_eq!(steps[..2], [LARGER, OWN], "{shrinks}");
}

/// An app started with text of another size than the system's is audited at that as it is, by every rule, after a
/// screen that larger text changed as before it.
#[test]
fn the_size_an_app_is_started_with_is_its_own() {
    let start = || {
        let mut driver = Driver::launch(Launch::headless(|| Notes(Wrong::Shrinks)))?;
        let scale = TextScale::ONE_AND_A_HALF;
        driver.top_window()?.set_text_scale(Some(scale))?;
        Ok(driver)
    };
    let explored = Explore::new(start)
        .steps(6)
        .audits([AuditRule::TextCut, AuditRule::Unnamed])
        .at_larger_text(TextScale::DOUBLE)
        .run()
        .expect("the notes are explored");
    println!("{explored}");
    let unnamed = explored
        .defects
        .iter()
        .find(|defect| defect.rule == AuditRule::Unnamed);
    let shown_at = unnamed.map(|defect| defect.text_scale);
    assert_eq!(shown_at, Some(None), "{explored}");
    let larger = &explored.audits_at_larger_text;
    assert!(larger.answered >= 1, "{explored}");
    assert!(
        usize::try_from(larger.answered).is_ok_and(|some| some <= explored.screens),
        "{explored}"
    );
    assert!(explored.audits.answered > larger.answered, "{explored}");
}
