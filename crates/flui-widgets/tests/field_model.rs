//! A mounted field between an input method, a keyboard and the application, beside a model of what
//! its text store promises each of them.
//!
//! A case is a list of steps: a session of the input method with a few edits, a key, a call of the
//! controller, the focus gone and back. After each step the store must answer the text, the
//! selection and the composition of the model, whose rules are those of `TextStoreEdit`. Two
//! witnesses stand beside it. The input method keeps a copy of the document from its own edits and
//! from what the observer is told, and the copy must be the document. The owner of the field keeps
//! the text `on_changed` gave it, and that must be the committed text. At the end every step is
//! undone and made again.
//!
//! What a composition stands for in the committed text while it lasts is the ledger's
//! (`CompositionLedger`), and the letters that join a step of the history are `editing_model`'s:
//! neither is said again here.

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};

use flui_foundation::testing::goals::{Goal, Goals, cases};
use flui_interaction::focus::FocusNode;
use flui_platform::EventTime;
use flui_platform::input::keyboard::{Code, Key, KeyEvent, KeyPress, KeyState, NamedKey};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Composition, Selection, TextChange, TextStore, TextStoreEdit, TextStoreError,
    TextStoreObserver, TextStoreRead,
};
use flui_testing::widgets::harness::{Harness, mount_with_ime};
use flui_widgets::{EditableText, FieldLines, TextEditingController};
use proptest::{collection::vec, prelude::*, sample::select};

/// An edit of a session. A place is a share of the text of 255.
#[derive(Clone, Copy, Debug)]
enum Edit {
    Replace(u8, u8, &'static str),
    Insert(&'static str),
    Select(u8, u8),
    Compose(u8, u8),
    /// The next text of the composition, over the one before it, or over the selection.
    Preedit(&'static str),
    EndComposition,
}

#[derive(Clone, Debug)]
enum Step {
    /// The input method edits the document under one lock.
    Session(Vec<Edit>),
    /// The input method puts in a text with line breaks, under a lock of its own.
    Breaks(u8, u8, &'static str),
    SetText(&'static str),
    InsertStr(&'static str),
    SetSelection(u8, u8),
    Type(char),
    Backspace,
    Undo,
    Redo,
    /// The focus leaves the field and comes back.
    Blur,
}

/// Every character here is a cluster of its own; one is a surrogate pair.
const TEXTS: [&str; 7] = ["a", "b", "ab", " ", "\u{1F468}", "a\u{1F468}b", ""];
const BREAKS: [&str; 5] = ["\n", "\r\n", "\r", "a\nb", "a\r\nb\rc"];

fn edit() -> impl Strategy<Value = Edit> {
    let text = || select(&TEXTS[..]);
    prop_oneof![
        2 => (any::<(u8, u8)>(), text()).prop_map(|((a, b), with)| Edit::Replace(a, b, with)),
        2 => text().prop_map(Edit::Insert),
        1 => any::<(u8, u8)>().prop_map(|(a, b)| Edit::Select(a, b)),
        2 => any::<(u8, u8)>().prop_map(|(a, b)| Edit::Compose(a, b)),
        4 => text().prop_map(Edit::Preedit),
        1 => Just(Edit::EndComposition),
    ]
}

fn step() -> impl Strategy<Value = Step> {
    let text = || select(&TEXTS[..]);
    prop_oneof![
        10 => vec(edit(), 1..4).prop_map(Step::Session),
        2 => (any::<(u8, u8)>(), select(&BREAKS[..])).prop_map(|((a, b), with)| Step::Breaks(a, b, with)),
        1 => text().prop_map(Step::SetText),
        1 => text().prop_map(Step::InsertStr),
        2 => any::<(u8, u8)>().prop_map(|(a, b)| Step::SetSelection(a, b)),
        2 => select(vec!['a', 'c']).prop_map(Step::Type),
        2 => Just(Step::Backspace),
        2 => Just(Step::Undo),
        1 => Just(Step::Redo),
        1 => Just(Step::Blur),
    ]
}

/// The document, counted in characters.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Doc {
    text: Vec<char>,
    anchor: usize,
    caret: usize,
    composed: Option<Range<usize>>,
}

impl Doc {
    fn of(text: &str) -> Self {
        let text: Vec<char> = text.chars().collect();
        Self {
            anchor: text.len(),
            caret: text.len(),
            text,
            composed: None,
        }
    }

    fn place(&self, share: u8) -> usize {
        usize::from(share) * self.text.len() / 255
    }

    fn span(&self, a: u8, b: u8) -> Range<usize> {
        let (a, b) = (self.place(a), self.place(b));
        a.min(b)..a.max(b)
    }

    fn selected(&self) -> Range<usize> {
        self.anchor.min(self.caret)..self.anchor.max(self.caret)
    }

    fn units(&self, at: usize) -> Utf16Offset {
        let units: usize = self.text[..at].iter().map(|it| it.len_utf16()).sum();
        Utf16Offset::new(units)
    }

    fn range(&self, chars: &Range<usize>) -> Utf16Range {
        Utf16Range::try_new(self.units(chars.start), self.units(chars.end)).expect("ordered")
    }

    fn string(&self) -> String {
        self.text.iter().collect()
    }

    /// The rule of `TextStoreEdit`: a caret after the text, and a composition the edit does not
    /// touch moves with its text, while one it touches ends.
    fn replace(&mut self, range: Range<usize>, with: &str) {
        let with: Vec<char> = with.chars().collect();
        self.composed = self.composed.take().and_then(|composed| {
            let moved = |at: usize| at + with.len() - range.len();
            if range.end <= composed.start {
                Some(moved(composed.start)..moved(composed.end))
            } else {
                (range.start >= composed.end).then_some(composed)
            }
        });
        self.caret = range.start + with.len();
        self.anchor = self.caret;
        self.text.splice(range, with);
    }

    /// What a session of the store reads.
    fn seen(session: &dyn TextStoreRead) -> Seen {
        let whole = Utf16Range::try_new(Utf16Offset::new(0), session.document_len());
        Seen {
            text: session.text(whole.expect("ordered")),
            selection: session.selection(),
            composed: session.composition().map(|it| it.range),
        }
    }

    fn shown(&self) -> Seen {
        Seen {
            text: Ok(self.string()),
            selection: Selection {
                anchor: self.units(self.anchor),
                active: self.units(self.caret),
            },
            composed: self.composed.as_ref().map(|it| self.range(it)),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Seen {
    text: Result<String, TextStoreError>,
    selection: Selection,
    composed: Option<Utf16Range>,
}

/// The input method's own copy of the document.
struct InputMethod {
    store: Weak<dyn TextStore>,
    copy: RefCell<Seen>,
    told: Cell<usize>,
}

impl InputMethod {
    fn read(&self) -> Seen {
        let store = self.store.upgrade().expect("the store tells its observer");
        store
            .read_now(Doc::seen)
            .expect("the store is read when it tells of a change")
    }
}

impl TextStoreObserver for InputMethod {
    fn text_changed(&self, change: TextChange) {
        self.told.set(self.told.get() + 1);
        let now = self.read().text.expect("the field is no secret");
        let units = |text: &str| text.encode_utf16().collect::<Vec<u16>>();
        let mut copy = units(self.copy.borrow().text.as_ref().expect("a text"));
        let new = units(&now)[change.start.get()..change.new_end.get()].to_vec();
        copy.splice(change.start.get()..change.old_end.get(), new);
        self.copy.borrow_mut().text = Ok(String::from_utf16(&copy).expect("whole characters"));
    }

    fn selection_changed(&self) {
        let now = self.read();
        let mut copy = self.copy.borrow_mut();
        (copy.selection, copy.composed) = (now.selection, now.composed);
    }

    fn composition_changed(&self) {
        self.told.set(self.told.get() + 1);
        let composed = self.read().composed;
        self.copy.borrow_mut().composed = composed;
    }

    fn layout_changed(&self) {}

    fn status_changed(&self) {}
}

/// The states the cases have to come to.
struct Reached {
    composed_over: Goal,
    cut_short: Goal,
    broken: Goal,
    left_composing: Goal,
    undone: Goal,
}

struct Run<'a> {
    harness: Harness,
    controller: TextEditingController,
    focus: Rc<FocusNode>,
    lines: FieldLines,
    method: Rc<InputMethod>,
    store: Rc<dyn TextStore>,
    doc: Doc,
    /// What the owner was given last, and how often it was called.
    owner: Rc<(RefCell<String>, Cell<usize>)>,
    /// The text the history begins with, and every committed text since.
    since: Vec<String>,
    reached: &'a Reached,
}

impl<'a> Run<'a> {
    fn open(lines: FieldLines, reached: &'a Reached) -> Self {
        let controller = TextEditingController::new();
        let focus = FocusNode::with_debug_label("field");
        let owner: Rc<(RefCell<String>, Cell<usize>)> = Rc::default();
        let heard = Rc::clone(&owner);
        let mut harness = mount_with_ime(
            EditableText::new(controller.clone(), Rc::clone(&focus))
                .lines(lines)
                .on_changed(move |_ctx, text| {
                    text.clone_into(&mut heard.0.borrow_mut());
                    heard.1.set(heard.1.get() + 1);
                }),
        );
        let _ = focus.request_focus();
        harness.tick();
        let (store, method) = Self::attach(&harness);
        Self {
            harness,
            controller,
            focus,
            lines,
            method,
            store,
            doc: Doc::default(),
            owner,
            since: vec![String::new()],
            reached,
        }
    }

    fn attach(harness: &Harness) -> (Rc<dyn TextStore>, Rc<InputMethod>) {
        let store = harness
            .active_text_store()
            .expect("the focused field takes text");
        let method = Rc::new(InputMethod {
            store: Rc::downgrade(&store),
            copy: RefCell::new(store.read_now(Doc::seen).expect("a lock")),
            told: Cell::new(0),
        });
        store.set_observer(Some(Rc::clone(&method) as Rc<dyn TextStoreObserver>));
        (store, method)
    }

    /// Makes `edits` under one lock, on the store and on the model beside it.
    fn session(&mut self, edits: &[Edit]) {
        let (mut doc, edits, step) = (self.doc.clone(), edits.to_vec(), format!("{edits:?}"));
        let over = self.reached.composed_over.clone();
        let cut = self.reached.cut_short.clone();
        let method = Rc::clone(&self.method);
        let end = self.store.edit_now(move |session| {
            for edit in edits {
                Self::edit(&mut doc, session, edit, &over, &cut);
                assert_eq!(Doc::seen(&*session), doc.shown(), "in {step} at {edit:?}");
            }
            // The store tells of what it took otherwise as the lock is let go.
            *method.copy.borrow_mut() = doc.shown();
            doc
        });
        self.doc = end.expect("nothing holds the lock");
    }

    fn edit(doc: &mut Doc, session: &mut dyn TextStoreEdit, edit: Edit, over: &Goal, cut: &Goal) {
        let composing = doc.composed.is_some();
        let compose = |doc: &Doc, range: &Range<usize>| {
            Some(Composition {
                range: doc.range(range),
                hides_caret: false,
            })
        };
        match edit {
            Edit::Replace(a, b, with) => {
                let range = doc.span(a, b);
                session
                    .replace(doc.range(&range), with)
                    .expect("a place in the text");
                doc.replace(range, with);
            }
            Edit::Insert(with) => {
                session.insert_at_selection(with).expect("a selection");
                doc.replace(doc.selected(), with);
            }
            Edit::Select(a, b) => {
                (doc.anchor, doc.caret) = (doc.place(a), doc.place(b));
                session
                    .set_selection(doc.shown().selection)
                    .expect("a place in the text");
            }
            Edit::Compose(a, b) => {
                let range = doc.span(a, b);
                session
                    .set_composition(compose(doc, &range))
                    .expect("a place in the text");
                over.reach_if(!range.is_empty());
                doc.composed = Some(range);
            }
            Edit::Preedit(with) => {
                let range = doc.composed.clone().unwrap_or_else(|| doc.selected());
                session
                    .replace(doc.range(&range), with)
                    .expect("a place in the text");
                doc.replace(range.clone(), with);
                let composed = range.start..doc.caret;
                session
                    .set_composition(compose(doc, &composed))
                    .expect("a place in the text");
                doc.composed = Some(composed);
            }
            Edit::EndComposition => {
                session
                    .set_composition(None)
                    .expect("the end of a composition");
                doc.composed = None;
            }
        }
        cut.reach_if(composing && doc.composed.is_none() && !matches!(edit, Edit::EndComposition));
    }

    fn breaks(&mut self, a: u8, b: u8, with: &'static str) {
        let range = self.doc.span(a, b);
        let at = self.doc.range(&range);
        let method = Rc::clone(&self.method);
        let end = self.store.edit_now(move |session| {
            let done = session.replace(at, with).map(|_| ());
            // It holds what it wrote until it is told of what the field took.
            *method.copy.borrow_mut() = Doc::seen(&*session);
            done
        });
        end.expect("nothing holds the lock")
            .expect("a place in the text");
        let taken = if self.lines.is_one() {
            with.replace(['\r', '\n'], "")
        } else {
            with.replace("\r\n", "\n").replace('\r', "\n")
        };
        self.doc.replace(range, &taken);
        self.reached.broken.reach_if(taken != with);
    }

    fn key(&mut self, key: Key) -> bool {
        let event = KeyEvent::new(
            KeyState::Down(KeyPress::First),
            key,
            Code::KeyA,
            EventTime::from_nanos(0),
        );
        self.harness
            .focus_manager()
            .dispatch_key_event(&event)
            .is_handled()
    }

    fn follow(&mut self, step: &Step) {
        let heard = self.owner.1.get();
        let committed = self.controller.committed_text();
        let mut owner_is_told = true;
        match *step {
            Step::Session(ref edits) => self.session(edits),
            Step::Breaks(a, b, with) => self.breaks(a, b, with),
            Step::SetText(text) => {
                owner_is_told = false;
                self.controller.set_text(text);
                if self.doc.string() != text {
                    self.doc = Doc::of(text);
                    self.since.clear();
                }
            }
            Step::InsertStr(text) => {
                owner_is_told = false;
                self.controller.insert_str(text);
                self.doc.replace(self.doc.selected(), text);
                self.doc.composed = None;
            }
            Step::SetSelection(a, b) => {
                (self.doc.anchor, self.doc.caret) = (self.doc.place(a), self.doc.place(b));
                let bytes = |at: usize| self.doc.text[..at].iter().map(|it| it.len_utf8()).sum();
                self.controller
                    .set_selection(bytes(self.doc.anchor), bytes(self.doc.caret));
            }
            Step::Type(letter) => {
                let _ = self.key(Key::character(letter.to_string()));
                // While it composes, the input method has the letter.
                if self.doc.composed.is_none() {
                    self.doc
                        .replace(self.doc.selected(), letter.encode_utf8(&mut [0; 4]));
                }
            }
            Step::Backspace => {
                let _ = self.key(Key::Named(NamedKey::Backspace));
                let mut gone = self.doc.selected();
                if gone.is_empty() {
                    gone.start = gone.start.saturating_sub(1);
                }
                if !gone.is_empty() {
                    self.doc.replace(gone, "");
                    self.doc.composed = None;
                }
            }
            Step::Undo | Step::Redo => {
                owner_is_told = false;
                let moved = if matches!(step, Step::Undo) {
                    self.controller.undo()
                } else {
                    self.controller.redo()
                };
                assert!(
                    !(moved && self.doc.composed.is_some()),
                    "a step taken back in a composition"
                );
                if moved {
                    self.reached.undone.reach_if(true);
                    self.adopt();
                }
            }
            Step::Blur => {
                self.reached
                    .left_composing
                    .reach_if(self.doc.composed.is_some());
                self.focus.unfocus();
                self.harness.tick();
                self.doc.composed = None;
                assert!(
                    !self.controller.is_composing(),
                    "no input method composes any more"
                );
                let _ = self.focus.request_focus();
                self.harness.tick();
                (self.store, self.method) = Self::attach(&self.harness);
            }
        }
        self.harness.tick();

        assert_eq!(self.controller.text(), self.doc.string(), "the text");
        let seen = self.store.read_now(Doc::seen).expect("a lock");
        assert_eq!(seen, self.doc.shown(), "the document");
        assert_eq!(
            *self.method.copy.borrow(),
            seen,
            "the copy of the input method"
        );
        let caret = self.doc.range(&(self.doc.caret..self.doc.caret));
        let placed = self
            .store
            .read_now(move |session| session.rect_for_range(caret));
        assert!(
            placed.expect("a lock").is_ok(),
            "the caret has a place after a frame"
        );

        let now = self.controller.committed_text();
        let calls = self.owner.1.get() - heard;
        if owner_is_told {
            assert_eq!(
                calls,
                usize::from(now != committed),
                "how often the owner was told"
            );
            assert_eq!(*self.owner.0.borrow(), now, "the text of the owner");
        } else {
            assert_eq!(calls, 0, "the application knows what it did");
            self.owner.0.borrow_mut().clone_from(&now);
        }
        if self.doc.composed.is_none() {
            assert_eq!(
                now,
                self.doc.string(),
                "what is committed with nothing composed"
            );
        }
        if matches!(step, Step::Undo | Step::Redo) {
            assert!(
                self.since.contains(&now),
                "{now:?} never stood in the field"
            );
        } else {
            self.since.push(now);
        }
    }

    /// The model takes the field as the history left it.
    fn adopt(&mut self) {
        let text = self.controller.text();
        let chars = |byte: usize| text[..byte].chars().count();
        let (selected, caret) = (
            self.controller.selection(),
            self.controller.caret_byte_offset(),
        );
        let anchor = if caret == selected.start {
            selected.end
        } else {
            selected.start
        };
        self.doc = Doc {
            text: text.chars().collect(),
            anchor: chars(anchor),
            caret: chars(caret),
            composed: None,
        };
    }

    /// Everything is undone and made again.
    fn finish(mut self) {
        self.follow(&Step::Blur);
        let (end, first) = (self.controller.text(), self.since[0].clone());
        while self.controller.undo() {
            let text = self.controller.text();
            assert!(
                self.since.contains(&text),
                "undone to {text:?}, of {:?}",
                self.since
            );
        }
        assert_eq!(self.controller.text(), first, "undone to the first");
        while self.controller.redo() {}
        // A step that was taken back before the end is made again too.
        let last = self.controller.text();
        assert!(
            self.since.contains(&last),
            "made again to {last:?}, not {end:?}"
        );
    }
}

/// Whatever the input method, the keyboard and the application do in turn, the store shows the
/// model's document, and the input method and the owner of the field know it.
#[test]
fn a_mounted_field_tells_each_side_what_the_model_holds() {
    let goals = Goals::new();
    let reached = Reached {
        composed_over: goals.must("a text that stood in the field was composed again"),
        cut_short: goals.must("an edit of the input method ended its composition"),
        broken: goals.must("a field took other line breaks than it was given"),
        left_composing: goals.must("the focus left a field that composed"),
        undone: goals.must("a step was taken back"),
    };
    proptest!(ProptestConfig::with_cases(cases(512)), |(many: bool, steps in vec(step(), 1..14))| {
        let lines = if many { FieldLines::many(1..=4) } else { FieldLines::ONE };
        let mut run = Run::open(lines, &reached);
        for step in &steps {
            run.follow(step);
        }
        run.finish();
    });
}

/// A focused field of `lines` that holds `text`, and the store an input method edits it through.
fn field(lines: FieldLines, text: &str) -> (Harness, TextEditingController, Rc<dyn TextStore>) {
    let controller = TextEditingController::with_text(text);
    let focus = FocusNode::with_debug_label("field");
    let mut harness =
        mount_with_ime(EditableText::new(controller.clone(), Rc::clone(&focus)).lines(lines));
    let _ = focus.request_focus();
    harness.tick();
    let store = harness.active_text_store().expect("the field takes text");
    (harness, controller, store)
}

fn units(start: usize, end: usize) -> Utf16Range {
    Utf16Range::try_new(Utf16Offset::new(start), Utf16Offset::new(end)).expect("ordered")
}

/// A `\r\n` written where a break ends the old text is one break, though the texts before and after
/// end alike in the middle of it; a `\r` written before a break of the field is a break of its own.
#[test]
fn a_break_written_over_a_break_is_one() {
    for (lines, range, with, text, caret) in [
        (FieldLines::many(..), units(0, 2), "\r\n", "\nb", 1),
        (FieldLines::many(..), units(1, 2), "\r\n", "a\nb", 2),
        (FieldLines::many(..), units(1, 1), "\r", "a\n\nb", 2),
        (FieldLines::ONE, units(0, 2), "\r\n", "b", 0),
    ] {
        let (_harness, controller, store) = field(lines, "a\nb");
        let written = store.edit_now(move |session| session.replace(range, with).map(|_| ()));
        written.expect("a lock").expect("a place in the text");
        assert_eq!(controller.text(), text, "{with:?} at {range:?}");
        assert_eq!(
            controller.caret_byte_offset(),
            caret,
            "{with:?} at {range:?}"
        );
        // A write that leaves the text as it was is no step.
        assert_eq!(controller.undo(), text != "a\nb");
        assert_eq!(controller.text(), "a\nb", "{with:?} at {range:?} undone");
    }
}

/// An input method that deletes what is selected may leave the caret before it. That is one step of
/// the history, a deletion.
#[test]
fn a_deletion_that_leaves_the_caret_before_it_is_undone() {
    let (_harness, controller, store) = field(FieldLines::ONE, "one two");
    controller.set_selection(4, 7);
    let edited = store.edit_now(|session| {
        session.insert_at_selection("")?;
        session.set_selection(Selection {
            anchor: Utf16Offset::new(1),
            active: Utf16Offset::new(1),
        })
    });
    edited.expect("a lock").expect("a place in the text");
    assert_eq!(controller.text(), "one ");
    assert_eq!(controller.caret_byte_offset(), 1);
    assert!(controller.undo());
    assert_eq!(controller.text(), "one two");
    assert_eq!(controller.selection(), 4..7);
}
