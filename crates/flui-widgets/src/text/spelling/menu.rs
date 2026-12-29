//! What a field's menu begins with on a misspelled word: its other spellings, "Add to
//! dictionary" and "Ignore" (ADR-0566 §5).

use std::ops::Range;
use std::rc::Rc;
use std::time::Duration;

use flui_platform::input::pointer::PressId;
use flui_scheduler::{AsyncDriver, TaskToken, TimerHandle};
use flui_view::{EventContext, WriterSource};

use super::FieldSpelling;
use crate::interaction::GestureCommand;
use crate::interaction::actions::{Action, ActionOutcome, Intent};
use crate::text::MenuOpening;
use crate::text::controller::TextEditingController;
use crate::text::editable_text::EditObserver;

/// How long a menu waits for the spellings. A press answered within 100 ms feels answered at
/// once, and a system's checker takes a few milliseconds but for its first word.
const PATIENCE: Duration = Duration::from_millis(150);

/// What the user does with one misspelled word.
#[derive(Clone, Debug)]
pub(in crate::text) enum SpellingIntent {
    /// Writes `with` over `misspelled`, which stands at `at`.
    Correct {
        at: Range<usize>,
        misspelled: Rc<str>,
        with: String,
    },
    /// Teaches the word to the system's dictionary.
    Learn(Rc<str>),
    /// Takes the word for right until the application ends.
    Ignore(Rc<str>),
}

impl Intent for SpellingIntent {}

/// What a field that waits needs of the runtime.
#[derive(Clone)]
pub(in crate::text) struct Clock {
    pub(in crate::text) driver: AsyncDriver,
    pub(in crate::text) timer: TimerHandle,
    pub(in crate::text) writer: WriterSource,
}

impl Clock {
    /// Runs `then` once `time` has passed, unless what it returns drops before.
    pub(super) fn after(&self, time: Duration, then: impl FnOnce() + 'static) -> TaskToken {
        let sleep = self.timer.sleep(time);
        self.driver.spawn_local(Box::pin(async move {
            sleep.await;
            then();
        }))
    }
}

/// The labels of the two items that are no spelling.
#[derive(Clone)]
pub(in crate::text) struct SpellingLabels {
    pub(in crate::text) learn: Rc<str>,
    pub(in crate::text) ignore: Rc<str>,
}

impl Default for SpellingLabels {
    fn default() -> Self {
        Self {
            learn: Rc::from("Add to dictionary"),
            ignore: Rc::from("Ignore"),
        }
    }
}

/// A menu that opens once the spellings of its word are there, or [`PATIENCE`] is over.
pub(super) struct WaitingMenu {
    opening: MenuOpening,
    at: Range<usize>,
    misspelled: Rc<str>,
    selection: Range<usize>,
    /// The press that asked for the menu, which the window system wants to know of as it opens.
    press: Option<PressId>,
    ticket: u64,
    /// Cancels the timer as it drops.
    _patience: TaskToken,
}

impl FieldSpelling {
    /// The labels in the language of the field.
    pub(in crate::text) fn set_labels(&self, labels: SpellingLabels) {
        self.labels.replace(labels);
    }

    /// Takes a menu about to open where the selection lies in a misspelled word, and opens it
    /// with what may be done with the word. Elsewhere it gives the menu back.
    pub(in crate::text) fn lead(self: &Rc<Self>, opening: MenuOpening) -> Result<(), MenuOpening> {
        // A word whose menu is asked for is written.
        if self.finish_word() {
            self.repaint.notify_listeners();
        }
        let parts = self.checker.borrow().as_ref().and_then(|checker| {
            let clock = checker.clock.clone()?;
            Some((checker.spelling.clone(), clock))
        });
        let (Some((spelling, clock)), Some(controller)) = (parts, self.controller()) else {
            return Err(opening);
        };
        let selection = controller.selection();
        let marked = self.marked();
        let Some(at) = marked
            .get(marked.partition_point(|word| word.end < selection.end))
            .filter(|word| word.start <= selection.start)
            .cloned()
        else {
            return Err(opening);
        };
        let value = controller.value();
        let Some(misspelled) = value.as_str().get(at.clone()).map(Rc::<str>::from) else {
            return Err(opening);
        };
        let ticket = self.menus.get().wrapping_add(1);
        self.menus.set(ticket);

        let field = Rc::downgrade(self);
        let patience = clock.after(PATIENCE, move || {
            if let Some(field) = field.upgrade() {
                field.open_waiting(ticket, Vec::new());
            }
        });
        let waiting = WaitingMenu {
            opening,
            at,
            misspelled: Rc::clone(&misspelled),
            selection,
            press: clock.writer.answered_press(),
            ticket,
            _patience: patience,
        };
        drop(self.waiting_menu.replace(Some(waiting)));
        let field = Rc::downgrade(self);
        spelling
            .suggest(&*misspelled)
            .on_complete(move |spellings| {
                if let Some(field) = field.upgrade() {
                    field.open_waiting(ticket, spellings.unwrap_or_default());
                }
            });
        Ok(())
    }

    /// Opens the menu that waits under `ticket`, unless it is open already, another took its
    /// place or the field moved on.
    fn open_waiting(&self, ticket: u64, spellings: Vec<String>) {
        let waiting = self
            .waiting_menu
            .borrow_mut()
            .take_if(|menu| menu.ticket == ticket);
        let Some(menu) = waiting else {
            return;
        };
        let WaitingMenu {
            opening,
            at,
            misspelled,
            selection,
            press,
            ..
        } = menu;
        let still_there = self.controller().is_some_and(|controller| {
            controller.selection() == selection && stands_at(&controller, &at, &misspelled)
        });
        let parts = self.checker.borrow().as_ref().and_then(|checker| {
            let clock = checker.clock.clone()?;
            Some((checker.spelling.clone(), clock.writer))
        });
        let Some((spelling, writer)) = parts.filter(|_| still_there) else {
            return;
        };
        let labels = self.labels.borrow().clone();
        let mut commands: Vec<GestureCommand> = spellings
            .into_iter()
            .map(|with| {
                let intent = SpellingIntent::Correct {
                    at: at.clone(),
                    misspelled: Rc::clone(&misspelled),
                    with: with.clone(),
                };
                GestureCommand::new(with, intent)
            })
            .collect();
        if spelling.learns() {
            let learn = SpellingIntent::Learn(Rc::clone(&misspelled));
            commands.push(GestureCommand::new(&*labels.learn, learn));
        }
        commands.push(GestureCommand::new(
            &*labels.ignore,
            SpellingIntent::Ignore(misspelled),
        ));
        writer.write_for_press(press, |ctx| opening.open(ctx, commands));
    }
}

/// Whether `word` is what `controller` has at `at`.
fn stands_at(controller: &TextEditingController, at: &Range<usize>, word: &str) -> bool {
    controller.value().as_str().get(at.clone()) == Some(word)
}

/// What the items do, recorded among the field's actions.
pub(in crate::text) struct SpellingAction {
    pub(in crate::text) field: Rc<FieldSpelling>,
    pub(in crate::text) edits: EditObserver,
}

impl Action<SpellingIntent> for SpellingAction {
    fn is_enabled(&self, intent: &SpellingIntent) -> bool {
        self.field.on.get()
            && match intent {
                SpellingIntent::Correct { at, misspelled, .. } => {
                    self.field.controller().is_some_and(|controller| {
                        !controller.is_composing() && stands_at(&controller, at, misspelled)
                    })
                }
                SpellingIntent::Learn(_) | SpellingIntent::Ignore(_) => true,
            }
    }

    fn invoke(&self, _ctx: &mut EventContext<'_>, intent: &SpellingIntent) -> ActionOutcome {
        if !self.is_enabled(intent) {
            return ActionOutcome::NotPerformed;
        }
        match intent {
            SpellingIntent::Correct { at, with, .. } => {
                let Some(controller) = self.field.controller() else {
                    return ActionOutcome::NotPerformed;
                };
                self.edits.around(|| controller.replace(at.clone(), with));
            }
            SpellingIntent::Learn(word) | SpellingIntent::Ignore(word) => {
                let checker = self.field.checker.borrow();
                let Some(spelling) = checker.as_ref().map(|checker| checker.spelling.clone())
                else {
                    return ActionOutcome::NotPerformed;
                };
                drop(checker);
                if matches!(intent, SpellingIntent::Learn(_)) {
                    spelling.learn(&**word);
                } else {
                    spelling.ignore(&**word);
                }
            }
        }
        ActionOutcome::Performed
    }
}
