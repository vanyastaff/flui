//! What a field knows of its spelling: [`FieldSpelling`] keeps the marks of its text and
//! asks the system's checker for the lines that changed (ADR-0566).

mod marks;
mod menu;

use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::{Rc, Weak};
use std::time::Duration;

use flui_foundation::{ChangeNotifier, Listenable, Subscription};
use flui_platform::text::spelling::Spelling;
use flui_scheduler::TaskToken;

use super::controller::TextEditingController;
use marks::Marks;
use menu::WaitingMenu;
pub(super) use menu::{Clock, SpellingAction, SpellingIntent, SpellingLabels};

/// How long a field waits for an answer before it asks on. A checker reads its dictionaries, or
/// asks for a session of the system's, before its first one.
const PATIENCE: Duration = Duration::from_secs(10);

/// The spelling of one field.
///
/// The checker and the listeners are called with no borrow held.
pub(super) struct FieldSpelling {
    controller: Weak<RefCell<TextEditingController>>,
    /// Told that the marks are others.
    repaint: Rc<ChangeNotifier>,
    checker: RefCell<Option<Checker>>,
    /// Whether the field is one that is checked.
    on: Cell<bool>,
    /// Whether the field ever hid its text: one that shows it since holds a secret still.
    is_secret: Cell<bool>,
    /// The answer that is on its way.
    waiting: RefCell<Option<Request>>,
    /// The ticket of the last request.
    requests: Cell<u64>,
    marks: RefCell<Marks>,
    /// Where the last edit left the caret, while it stands there: the word that ends there is
    /// still being written.
    writing: Cell<Option<usize>>,
    /// The marks as the field shows them, until they are others.
    shown: RefCell<Option<Rc<[Range<usize>]>>>,
    labels: RefCell<SpellingLabels>,
    waiting_menu: RefCell<Option<WaitingMenu>>,
    /// The ticket of the last menu that waited.
    menus: Cell<u64>,
}

/// A request that is out.
struct Request {
    ticket: u64,
    /// Cancels the timer as it drops.
    _patience: Option<TaskToken>,
}

struct Checker {
    spelling: Spelling,
    /// `None` in a tree no runtime drives, where no menu waits.
    clock: Option<Clock>,
    _changes: Subscription,
}

impl FieldSpelling {
    /// The spelling of a field whose text is `controller`'s, with no checker yet.
    pub(super) fn new(
        controller: &Rc<RefCell<TextEditingController>>,
        repaint: Rc<ChangeNotifier>,
    ) -> Rc<Self> {
        Rc::new(Self {
            controller: Rc::downgrade(controller),
            repaint,
            checker: RefCell::default(),
            on: Cell::new(false),
            is_secret: Cell::new(false),
            waiting: RefCell::default(),
            requests: Cell::new(0),
            marks: RefCell::default(),
            writing: Cell::new(None),
            shown: RefCell::default(),
            labels: RefCell::default(),
            waiting_menu: RefCell::default(),
            menus: Cell::new(0),
        })
    }

    /// Ask `spelling` from now on, first about the text the field came with.
    pub(super) fn acquire(self: &Rc<Self>, spelling: Spelling, clock: Option<Clock>) {
        let field = Rc::downgrade(self);
        let changes = spelling.listen(Rc::new(move || {
            if let Some(field) = field.upgrade() {
                field.marks.borrow_mut().reopen();
                field.ask();
            }
        }));
        let checker = Checker {
            spelling,
            clock,
            _changes: changes,
        };
        drop(self.checker.replace(Some(checker)));
        self.controller_replaced();
    }

    /// The field hides its text: it is checked no more, whatever it becomes.
    pub(super) fn hides_text(self: &Rc<Self>) {
        self.is_secret.set(true);
        self.follow(false);
    }

    /// Whether the field is to be checked: an edited one of words.
    pub(super) fn follow(self: &Rc<Self>, checked: bool) {
        let checked = checked && !self.is_secret.get();
        if self.on.replace(checked) == checked {
            return;
        }
        if checked {
            self.controller_replaced();
        } else {
            drop(self.marks.take());
            drop(self.shown.take());
            drop(self.waiting_menu.take());
            drop(self.waiting.take());
            self.writing.set(None);
        }
    }

    /// The field's controller is another, whose text was written before.
    pub(super) fn controller_replaced(self: &Rc<Self>) {
        self.controller_changed();
        self.finish_word();
    }

    /// The field is gone: ask no more.
    pub(super) fn release(self: &Rc<Self>) {
        self.follow(false);
        drop(self.checker.take());
    }

    /// The text or the caret is another.
    pub(super) fn controller_changed(self: &Rc<Self>) {
        if !self.on.get() || self.checker.borrow().is_none() {
            return;
        }
        let Some(controller) = self.controller() else {
            return;
        };
        let (text, caret) = (controller.value(), controller.caret_byte_offset());
        if self.marks.borrow_mut().set_text(text.as_str()) {
            self.writing.set(Some(caret));
            drop(self.shown.take());
            self.ask();
        } else if self.writing.get().is_some_and(|at| at != caret) {
            self.finish_word();
        }
    }

    /// The user writes the word at the caret no more; whether they did.
    fn finish_word(&self) -> bool {
        let wrote = self.writing.take().is_some();
        if wrote {
            drop(self.shown.take());
        }
        wrote
    }

    fn controller(&self) -> Option<TextEditingController> {
        self.controller
            .upgrade()
            .map(|controller| controller.borrow().clone())
    }

    /// Ask for what is not checked, unless an answer is on its way already.
    fn ask(self: &Rc<Self>) {
        if self.waiting.borrow().is_some() || !self.on.get() {
            return;
        }
        let parts = self.checker.borrow();
        let Some((spelling, clock)) = parts
            .as_ref()
            .map(|checker| (checker.spelling.clone(), checker.clock.clone()))
        else {
            return;
        };
        drop(parts);
        let caret = self
            .controller()
            .map_or(0, |controller| controller.caret_byte_offset());
        let Some(text) = self.marks.borrow_mut().ask(caret) else {
            return;
        };
        let ticket = self.requests.get().wrapping_add(1);
        self.requests.set(ticket);
        // A checker that gave up, or never says so, knows of no mistake.
        let patience = clock.map(|clock| {
            let field = Rc::downgrade(self);
            clock.after(PATIENCE, move || {
                if let Some(field) = field.upgrade() {
                    field.answered(ticket, &[]);
                }
            })
        });
        self.waiting.replace(Some(Request {
            ticket,
            _patience: patience,
        }));
        let field = Rc::downgrade(self);
        spelling.check(text).on_complete(move |words| {
            if let Some(field) = field.upgrade() {
                field.answered(ticket, &words.unwrap_or_default());
            }
        });
    }

    /// The request of `ticket` is answered by `words`, unless it was already.
    fn answered(self: &Rc<Self>, ticket: u64, words: &[Range<usize>]) {
        let request = self
            .waiting
            .borrow_mut()
            .take_if(|request| request.ticket == ticket);
        if request.is_none() {
            return;
        }
        let written = self.writing.get();
        let changed = self.marks.borrow_mut().answer(words, written);
        if changed {
            drop(self.shown.take());
        }
        self.ask();
        if changed {
            self.repaint.notify_listeners();
        }
    }

    /// The words with a mark, in the order of the text, in a field that is `focused` or not:
    /// where it is not, nobody writes a word.
    pub(super) fn shown(&self, focused: bool) -> Rc<[Range<usize>]> {
        if !focused {
            self.finish_word();
        }
        self.marked()
    }

    fn marked(&self) -> Rc<[Range<usize>]> {
        if let Some(shown) = &*self.shown.borrow() {
            return Rc::clone(shown);
        }
        let writing = self.writing.get();
        let shown: Rc<[Range<usize>]> = self
            .marks
            .borrow()
            .words()
            .filter(|word| writing != Some(word.end))
            .collect();
        *self.shown.borrow_mut() = Some(Rc::clone(&shown));
        shown
    }
}
