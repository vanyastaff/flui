//! The mounted `EditableText` against the text-store conformance kit
//! (ADR-0090 §4): the built-in field passes the same kit a third-party field
//! runs: plain, obscured and of many lines.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_platform::text::store::TextStore;
use flui_testing::scenario::Tester;
use flui_testing::text_store_kit::{self, FixtureCapabilities, KIT_VERSION, TextStoreFixture};
use flui_widgets::{EditableText, FieldLines, TextEditingController};

use crate::common::{named_field, served};

type OwnerHook = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

/// A focused, mounted `EditableText` whose `on_changed` calls are counted
/// and run the kit's owner hook.
struct EditableTextFixture {
    t: Tester,
    controller: TextEditingController,
    changes: Rc<Cell<usize>>,
    hook: OwnerHook,
    obscured: bool,
}

impl EditableTextFixture {
    fn new(obscured: bool, lines: FieldLines) -> Self {
        let controller = TextEditingController::new();
        let focus_node = FocusNode::with_debug_label("kit field");
        let changes = Rc::new(Cell::new(0));
        let hook: OwnerHook = Rc::new(RefCell::new(None));
        let (counted, hooked) = (Rc::clone(&changes), Rc::clone(&hook));
        let mut t = served(named_field(
            EditableText::new(controller.clone(), Rc::clone(&focus_node))
                .obscure_text(obscured)
                .lines(lines)
                .on_changed(move |_ctx, _| {
                    counted.set(counted.get() + 1);
                    let hook = hooked.borrow().clone();
                    if let Some(hook) = hook {
                        hook();
                    }
                }),
        ));
        let _ = focus_node.request_focus();
        t.pump();
        Self {
            t,
            controller,
            changes,
            hook,
            obscured,
        }
    }
}

impl TextStoreFixture for EditableTextFixture {
    fn store(&mut self) -> Rc<dyn TextStore> {
        self.t
            .platform()
            .text_services()
            .focused_store()
            .expect("the focused field is the active IME client")
    }

    fn reset(&mut self, text: &str) {
        self.store().set_observer(None);
        // Through empty, so the caret lands at the end and any composition
        // ends even when `text` is what the field already holds.
        self.controller.set_text("");
        self.controller.set_text(text);
        self.t.pump();
    }

    fn app_replace_all(&mut self, text: &str) {
        self.controller.set_text(text);
        self.t.pump();
    }

    fn application_editor(&self) -> Rc<dyn Fn(&str)> {
        let controller = self.controller.clone();
        Rc::new(move |text| controller.set_text(text))
    }

    fn pump(&mut self) {
        self.t.pump();
    }

    fn owner_notifications(&self) -> usize {
        self.changes.get()
    }

    fn set_owner_hook(&mut self, hook: Option<Rc<dyn Fn()>>) {
        *self.hook.borrow_mut() = hook;
    }

    fn capabilities(&self) -> FixtureCapabilities {
        FixtureCapabilities::new()
            .with_geometry(true)
            .with_protected(self.obscured)
    }
}

/// Runs the current conformance version (`KIT_VERSION`), not version 1:
/// the name predates version 2.
#[test]
pub(crate) fn editable_text_conforms_to_kit_v1() {
    text_store_kit::assert_conforms(
        &mut EditableTextFixture::new(false, FieldLines::ONE),
        KIT_VERSION,
    );
}

/// Runs the current conformance version (`KIT_VERSION`), not version 1:
/// the name predates version 2.
#[test]
pub(crate) fn obscured_editable_text_conforms_to_kit_v1() {
    text_store_kit::assert_conforms(
        &mut EditableTextFixture::new(true, FieldLines::ONE),
        KIT_VERSION,
    );
}

/// A field of many lines keeps the same store contract.
#[test]
pub(crate) fn an_editable_text_of_many_lines_conforms_to_the_kit() {
    let mut fixture = EditableTextFixture::new(false, FieldLines::many(2..=4));
    text_store_kit::assert_conforms(&mut fixture, KIT_VERSION);
}
