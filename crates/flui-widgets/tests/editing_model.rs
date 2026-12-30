//! A field's controller beside a model of what its documentation promises.
//!
//! A case is a list of edits, moves and steps through the history, each a public call. After each
//! one the controller must hold the text, the placeholders, the selection and its direction, and the
//! steps to undo and redo that the model holds, and must have told its listeners once if anything
//! changed or something was inserted, an empty text included, and never otherwise. `proptest` cuts a
//! failing case down to the few steps it needs, and those are what to put in a table test of
//! `editable_text_history` or `editing_value`.
//!
//! The model is slow and plain on purpose. It finds a boundary by listing all of them, a step of
//! its history holds the whole field before and after, and whether an edit joins the step before it
//! is read from what the edit was. The controller works from the line around the caret and the
//! shortest difference between two texts. Both take the characters and words of a text from
//! `flui_painting::text_boundaries`, whose own tests hold those.
//!
//! What only a mounted field does is not here: what its text store writes for an input method, a
//! composition included, for autocorrect or for assistive technology, a paste where a press landed,
//! and the keys that delete, open or transpose by lines. The limits of the history, a thousand steps
//! and a mebibyte, are further than a case goes.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::rc::Rc;

use flui_foundation::Listenable as _;
use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_painting::text_boundaries::{graphemes, word_starts};
use flui_view::{BoxedView, ViewExt as _};
use flui_widgets::{
    EditingSnapshot, PlaceholderContent, PlaceholderHandle, PlaceholderId, SizedBox,
    TextEditingController,
};
use proptest::{collection::vec, prelude::*, sample::select};

const MARK: char = '\u{FFFC}';

/// One call of the controller. A place is a share of the text of 255, so that it lands inside
/// characters too and stays in the text as the text shrinks.
#[derive(Clone, Copy, Debug)]
enum Step {
    Insert(&'static str),
    InsertPlaceholder,
    /// Remove the placeholder at this share of the ones the text holds.
    RemovePlaceholder(u8),
    Backspace,
    DeleteForward,
    DeleteWordBackward,
    DeleteWordForward,
    Move(Way),
    Extend(Way),
    /// Select from the first place to the second.
    Select(u8, u8),
    SetText(&'static str),
    /// Keep the value the field holds.
    Keep,
    /// Put the value kept last back in the field.
    PutBack,
    Undo,
    Redo,
}

#[derive(Clone, Copy, Debug)]
enum Way {
    Left,
    Right,
    WordLeft,
    WordRight,
    Home,
    End,
}

/// What is typed or pasted. Equal letters stand beside each other, words have spaces and
/// punctuation between them, and a mark, a joiner or half a flag joins the character beside it.
const TEXTS: [&str; 14] = [
    "a",
    "a",
    "b",
    "ab",
    " ",
    "\n",
    ".",
    "e\u{301}",
    "\u{301}",
    "\u{200D}",
    "\u{1F468}",
    "\u{1F1FA}",
    "two words",
    "",
];

fn way() -> impl Strategy<Value = Way> {
    select(vec![
        Way::Left,
        Way::Right,
        Way::WordLeft,
        Way::WordRight,
        Way::Home,
        Way::End,
    ])
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        8 => select(&TEXTS[..]).prop_map(Step::Insert),
        2 => Just(Step::InsertPlaceholder),
        1 => any::<u8>().prop_map(Step::RemovePlaceholder),
        3 => Just(Step::Backspace),
        2 => Just(Step::DeleteForward),
        1 => Just(Step::DeleteWordBackward),
        1 => Just(Step::DeleteWordForward),
        3 => way().prop_map(Step::Move),
        3 => way().prop_map(Step::Extend),
        2 => any::<(u8, u8)>().prop_map(|(anchor, caret)| Step::Select(anchor, caret)),
        1 => select(&TEXTS[..]).prop_map(Step::SetText),
        1 => Just(Step::Keep),
        1 => Just(Step::PutBack),
        5 => Just(Step::Undo),
        3 => Just(Step::Redo),
    ]
}

/// The content of a placeholder, counted while it lives.
struct Chip {
    _alive: Rc<()>,
}

impl PlaceholderContent for Chip {
    fn build(&self, _placeholder: PlaceholderHandle) -> BoxedView {
        SizedBox::new(8.0, 8.0).boxed()
    }
}

/// What a field shows: its text, its placeholders by the byte they stand at, and the two ends of
/// its selection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Field {
    text: String,
    placeholders: BTreeMap<usize, PlaceholderId>,
    anchor: usize,
    caret: usize,
}

impl Field {
    /// What `controller` shows.
    fn of(controller: &TextEditingController) -> Self {
        let value = controller.value();
        let selected = controller.selection();
        let caret = controller.caret_byte_offset();
        Self {
            text: value.as_str().to_owned(),
            placeholders: value
                .placeholders()
                .map(|placeholder| (placeholder.offset(), placeholder.id()))
                .collect(),
            anchor: if caret == selected.start {
                selected.end
            } else {
                selected.start
            },
            caret,
        }
    }

    fn selected(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn holds_the_value_of(&self, other: &Self) -> bool {
        self.text == other.text && self.placeholders == other.placeholders
    }

    /// The first end of a character at or after `offset`.
    fn snapped(&self, offset: usize) -> usize {
        let ends = std::iter::once(0).chain(graphemes(&self.text).map(|range| range.end));
        ends.into_iter()
            .find(|&end| end >= offset)
            .unwrap_or(self.text.len())
    }

    /// Where a caret at `from` goes.
    fn there(&self, way: Way, from: usize) -> usize {
        let characters = || graphemes(&self.text).map(|range| range.start);
        let words = || word_starts(&self.text);
        match way {
            Way::Left => characters().filter(|&at| at < from).last().unwrap_or(0),
            Way::WordLeft => words().filter(|&at| at < from).last().unwrap_or(0),
            Way::Right => characters()
                .find(|&at| at > from)
                .unwrap_or(self.text.len()),
            Way::WordRight => words().find(|&at| at > from).unwrap_or(self.text.len()),
            Way::Home => 0,
            Way::End => self.text.len(),
        }
    }

    fn select(&mut self, anchor: usize, caret: usize) {
        (self.anchor, self.caret) = (self.snapped(anchor), self.snapped(caret));
    }

    /// Puts `with` in place of `range`, and moves the placeholders after it.
    fn replace(&mut self, range: Range<usize>, with: &str) {
        self.text.replace_range(range.clone(), with);
        self.placeholders = std::mem::take(&mut self.placeholders)
            .into_iter()
            .filter(|(at, _)| !range.contains(at))
            .map(|(at, id)| {
                let at = if at < range.start {
                    at
                } else {
                    at - range.len() + with.len()
                };
                (at, id)
            })
            .collect();
    }
}

/// What an edit did, as far as the edit after it asks.
#[derive(Clone, Debug)]
enum Edit {
    /// This one character was put in, `over` a selection or at a caret, and ends at `end`.
    Typed {
        text: &'static str,
        end: usize,
        over: bool,
    },
    /// This one character was taken out.
    Deleted(Range<usize>),
    Other,
}

/// One step of the history: the field on either side of it, and the last edit that joined it.
struct Change {
    before: Field,
    after: Field,
    last: Edit,
}

impl Change {
    /// Whether `edit`, made with `before` in the field, goes on with what this step did last.
    fn goes_on(&self, edit: &Edit, before: &Field) -> bool {
        // The caret is where the step left it.
        self.after == *before
            && match (&self.last, edit) {
                (
                    Edit::Typed {
                        text: typed, end, ..
                    },
                    Edit::Typed {
                        text,
                        end: next,
                        over: false,
                    },
                ) => {
                    let begins_a_word = typed.ends_with(char::is_whitespace)
                        && !text.starts_with(char::is_whitespace);
                    *end + text.len() == *next && !begins_a_word
                }
                (Edit::Deleted(gone), Edit::Deleted(next)) => {
                    next.end == gone.start || next.start == gone.start
                }
                _ => false,
            }
    }
}

/// What the controller promises.
#[derive(Default)]
struct Model {
    field: Field,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// Whether the newest step takes no more edits: it was made again, or one was undone since.
    closed: bool,
    kept: Option<Field>,
}

impl Model {
    /// The field is `after` now, by `edit`.
    fn edited(&mut self, after: Field, edit: Edit) {
        let before = std::mem::replace(&mut self.field, after);
        if before.holds_the_value_of(&self.field) {
            return;
        }
        self.redo.clear();
        let after = self.field.clone();
        match self.undo.last_mut() {
            Some(step) if !self.closed && step.goes_on(&edit, &before) => {
                step.after = after;
                step.last = edit;
            }
            _ => self.undo.push(Change {
                before,
                after,
                last: edit,
            }),
        }
        self.closed = false;
    }

    /// `with` stands where `range` stood, and the caret after it.
    fn write(&mut self, range: Range<usize>, with: &'static str) {
        let typed = range == self.field.selected() && with != "\n" && graphemes(with).count() == 1;
        let taken = &self.field.text[range.clone()];
        let deleted = with.is_empty() && !taken.contains(MARK) && graphemes(taken).count() == 1;
        let end = range.start + with.len();
        let edit = if typed {
            Edit::Typed {
                text: with,
                end,
                over: !range.is_empty(),
            }
        } else if deleted {
            Edit::Deleted(range.clone())
        } else {
            Edit::Other
        };
        let mut after = self.field.clone();
        after.replace(range, with);
        after.select(end, end);
        self.edited(after, edit);
    }

    /// Takes out what is selected, or what a caret going `way` passes over.
    fn delete(&mut self, way: Way) {
        let mut range = self.field.selected();
        if range.is_empty() {
            let there = self.field.there(way, self.field.caret);
            range = there.min(range.start)..there.max(range.start);
        }
        if !range.is_empty() {
            self.write(range, "");
        }
    }

    fn insert_placeholder(&mut self, id: PlaceholderId) {
        let (mut after, range) = (self.field.clone(), self.field.selected());
        after.replace(range.clone(), MARK.encode_utf8(&mut [0; 3]));
        after.placeholders.insert(range.start, id);
        let end = range.start + MARK.len_utf8();
        after.select(end, end);
        self.edited(after, Edit::Other);
    }

    fn remove_placeholder(&mut self, at: usize) {
        let mut after = self.field.clone();
        after.replace(at..at + MARK.len_utf8(), "");
        let moved = |end: usize| if end > at { end - MARK.len_utf8() } else { end };
        after.select(moved(after.anchor), moved(after.caret));
        self.edited(after, Edit::Other);
    }

    fn go(&mut self, way: Way) {
        let selected = self.field.selected();
        let there = match way {
            Way::Left if !selected.is_empty() => selected.start,
            Way::Right if !selected.is_empty() => selected.end,
            _ => self.field.there(way, self.field.caret),
        };
        (self.field.anchor, self.field.caret) = (there, there);
    }

    /// Another value is put in the field, and the history begins with it.
    fn begin_anew(&mut self, value: Field) {
        if value.holds_the_value_of(&self.field) {
            return;
        }
        let end = value.text.len();
        self.field = value;
        self.field.select(end, end);
        self.undo.clear();
        self.redo.clear();
        self.closed = false;
    }

    fn undo(&mut self) -> bool {
        let Some(step) = self.undo.pop() else {
            return false;
        };
        self.field = step.before.clone();
        self.redo.push(step);
        self.closed = true;
        true
    }

    fn redo(&mut self) -> bool {
        let Some(step) = self.redo.pop() else {
            return false;
        };
        self.field = step.after.clone();
        self.undo.push(step);
        self.closed = true;
        true
    }

    /// The placeholders whose contents something can still bring back.
    fn reachable(&self) -> BTreeSet<PlaceholderId> {
        let steps = self.undo.iter().chain(&self.redo);
        steps
            .flat_map(|step| [&step.before, &step.after])
            .chain([&self.field])
            .chain(&self.kept)
            .flat_map(|field| field.placeholders.values().copied())
            .collect()
    }
}

/// The states the cases have to come to.
struct Reached {
    inside: Goal,
    joined: Goal,
    nearly_the_same: Goal,
    chip_back: Goal,
    chip_gone: Goal,
    redone: Goal,
    whole_history: Goal,
}

/// The share `part` of `whole`, of 255.
fn share(part: u8, whole: usize) -> usize {
    usize::from(part) * whole / 255
}

/// Whether one of the two texts is the other with a character more at an end.
fn one_apart(a: &str, b: &str) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    [long.strip_prefix(short), long.strip_suffix(short)]
        .into_iter()
        .flatten()
        .any(|rest| graphemes(rest).count() == 1)
}

/// Does `step` on the controller and on the model, and answers what the controller returned and
/// what the model says it should have.
fn both(
    step: Step,
    controller: &TextEditingController,
    kept: &mut Option<EditingSnapshot>,
    alive: &Rc<()>,
    model: &mut Model,
    reached: &Reached,
) {
    let mut answers = (true, true);
    match step {
        Step::Insert(text) => {
            let selected = &model.field.text[model.field.selected()];
            reached
                .nearly_the_same
                .reach_if(!selected.is_empty() && !text.is_empty() && one_apart(selected, text));
            controller.insert_str(text);
            model.write(model.field.selected(), text);
        }
        Step::InsertPlaceholder => {
            let chip = Chip {
                _alive: Rc::clone(alive),
            };
            let id = controller
                .insert_placeholder(chip)
                .expect("a case makes a few placeholders");
            model.insert_placeholder(id);
        }
        Step::RemovePlaceholder(part) => {
            let held: Vec<_> = model.field.placeholders.clone().into_iter().collect();
            let Some(last) = held.len().checked_sub(1) else {
                return;
            };
            let (at, id) = held[share(part, last)];
            answers.0 = controller.remove_placeholder(id);
            assert!(!controller.remove_placeholder(id), "it is gone");
            model.remove_placeholder(at);
        }
        Step::Backspace => {
            controller.backspace();
            model.delete(Way::Left);
        }
        Step::DeleteForward => {
            controller.delete_forward();
            model.delete(Way::Right);
        }
        Step::DeleteWordBackward => {
            controller.delete_word_backward();
            model.delete(Way::WordLeft);
        }
        Step::DeleteWordForward => {
            controller.delete_word_forward();
            model.delete(Way::WordRight);
        }
        Step::Move(way) => {
            match way {
                Way::Left => controller.move_caret_left(),
                Way::Right => controller.move_caret_right(),
                Way::WordLeft => controller.move_caret_word_left(),
                Way::WordRight => controller.move_caret_word_right(),
                Way::Home => controller.move_caret_home(),
                Way::End => controller.move_caret_end(),
            }
            model.go(way);
        }
        Step::Extend(way) => {
            match way {
                Way::Left => controller.extend_selection_left(),
                Way::Right => controller.extend_selection_right(),
                Way::WordLeft => controller.extend_selection_word_left(),
                Way::WordRight => controller.extend_selection_word_right(),
                Way::Home => controller.extend_selection_home(),
                Way::End => controller.extend_selection_end(),
            }
            model.field.caret = model.field.there(way, model.field.caret);
        }
        Step::Select(anchor, caret) => {
            // One past the end is a place an application may name too.
            let whole = model.field.text.len() + 1;
            let (anchor, caret) = (share(anchor, whole), share(caret, whole));
            if anchor == caret {
                controller.set_caret_byte_offset(caret);
            } else {
                controller.set_selection(anchor, caret);
            }
            reached
                .inside
                .reach_if(caret < whole && model.field.snapped(caret) != caret);
            model.field.select(anchor, caret);
        }
        Step::SetText(text) => {
            if text.is_empty() {
                controller.clear();
            } else {
                controller.set_text(text);
            }
            model.begin_anew(Field {
                text: text.to_owned(),
                ..Field::default()
            });
        }
        Step::Keep => {
            *kept = Some(controller.value());
            model.kept = Some(model.field.clone());
        }
        Step::PutBack => {
            if let Some(value) = kept.clone() {
                controller.set_value(value);
            }
            if let Some(field) = model.kept.clone() {
                model.begin_anew(field);
            }
        }
        Step::Undo => {
            let held = model.field.placeholders.len();
            answers = (controller.undo(), model.undo());
            reached
                .chip_back
                .reach_if(model.field.placeholders.len() > held);
        }
        Step::Redo => {
            answers = (controller.redo(), model.redo());
            reached.redone.reach_if(answers.1);
        }
    }
    assert_eq!(answers.0, answers.1, "what the call answered");
}

/// Does `steps` on a controller, the model beside it.
fn follow(steps: &[Step], reached: &Reached) {
    let controller = TextEditingController::new();
    let told = Rc::new(Cell::new(0));
    let _listening = controller.listen(Rc::new({
        let told = Rc::clone(&told);
        move || told.set(told.get() + 1)
    }));
    let alive = Rc::new(());
    let mut kept = None;
    let mut model = Model::default();
    let mut made = 0;

    for (at, &step) in steps.iter().enumerate() {
        let (before, history) = (model.field.clone(), model.undo.len());
        let beside = controller.caret_position();
        told.set(0);
        both(step, &controller, &mut kept, &alive, &mut model, reached);

        let steps = &steps[..=at];
        assert_eq!(
            Field::of(&controller),
            model.field,
            "the field after {steps:?}"
        );
        assert_eq!(
            (controller.can_undo(), controller.can_redo()),
            (!model.undo.is_empty(), !model.redo.is_empty()),
            "what can be undone and redone after {steps:?}"
        );
        // An insertion says it happened though it put nothing in, and an undo and a redo say what
        // can be undone now, though they may give back the same field.
        let changed = model.field != before
            || matches!(step, Step::Insert(_))
            || matches!(step, Step::Undo | Step::Redo) && model.undo.len() != history
            || controller.caret_position() != beside;
        assert_eq!(
            told.get(),
            usize::from(changed),
            "how often the listeners were told by the last of {steps:?}"
        );
        let held = model.reachable().len();
        assert_eq!(
            Rc::strong_count(&alive) - 1,
            held,
            "the contents kept after {steps:?}"
        );
        made += usize::from(matches!(step, Step::InsertPlaceholder));
        reached.chip_gone.reach_if(made > held);
        reached.joined.reach_if(
            matches!(
                step,
                Step::Insert(_) | Step::Backspace | Step::DeleteForward
            ) && !before.holds_the_value_of(&model.field)
                && model.undo.len() == history,
        );
    }

    // To the first step and back: what each undo and redo leaves is as it was.
    let end = model.undo.len();
    while model.undo() {
        assert!(controller.undo(), "a step of {steps:?} is missing");
        assert_eq!(
            Field::of(&controller),
            model.field,
            "undone after {steps:?}"
        );
    }
    assert!(
        !controller.can_undo(),
        "a step before the first of {steps:?}"
    );
    while model.redo() {
        assert!(controller.redo(), "an undone step of {steps:?} is missing");
        assert_eq!(
            Field::of(&controller),
            model.field,
            "redone after {steps:?}"
        );
    }
    assert!(!controller.can_redo(), "a step past the last of {steps:?}");
    reached.whole_history.reach_if(end > 2);
}

/// Any edits in any order leave what the model holds.
#[test]
fn a_controller_does_what_the_model_of_editing_says() {
    let goals = Goals::new();
    let reached = Reached {
        inside: goals.must("a caret was asked for inside a character"),
        joined: goals.must("an edit joined the step before it"),
        nearly_the_same: goals.must("a selection was replaced by a text one character away"),
        chip_back: goals.must("an undo brought a placeholder back"),
        chip_gone: goals.must("the content of a placeholder was let go"),
        redone: goals.must("a step was made again"),
        whole_history: goals.must("three steps and more were undone and made again"),
    };
    // Letters typed over a selection and selected again are the field from before them, and the
    // undo of them is told of all the same.
    let given_back = [
        Step::SetText("b"),
        Step::Insert("ab"),
        Step::Move(Way::Left),
        Step::Extend(Way::WordLeft),
        Step::Insert("b"),
        Step::Insert("a"),
        Step::Extend(Way::WordLeft),
        Step::Undo,
    ];
    follow(&given_back, &reached);
    proptest!(ProptestConfig::with_cases(cases(4096)), |(steps in vec(step(), 1..48))| {
        follow(&steps, &reached);
    });
}
