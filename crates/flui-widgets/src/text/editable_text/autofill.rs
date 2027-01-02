//! What a field that the system may fill offers it
//! ([`TextInputOptions::autofill`](flui_platform::text::store::TextInputOptions::autofill)),
//! whether or not it has the focus (ADR-0647).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_interaction::focus::FocusNode;
use flui_interaction::text_input::{AutofillOffer, AutofillSource, TextInputHandle};
use flui_platform::text::autofill::AutofillFormId;
use flui_platform::text::store::TextStore;

use super::super::text_store::EditableTextStore;
use crate::form::{Form, FormHandle};
use crate::text::TextEditingController;
use flui_view::prelude::*;

/// The mounted field as the system reads and fills it: every part is read at
/// the time it is asked for.
struct FillableEditableText {
    input: TextInputHandle,
    store: Rc<EditableTextStore>,
    controller: Rc<RefCell<TextEditingController>>,
    focus_node: Rc<RefCell<Rc<FocusNode>>>,
    enabled: Rc<Cell<bool>>,
    read_only: Rc<Cell<bool>>,
    form: Rc<RefCell<Option<FormHandle>>>,
}

impl AutofillSource for FillableEditableText {
    fn store(&self) -> Rc<dyn TextStore> {
        Rc::clone(&self.store) as Rc<dyn TextStore>
    }

    fn text(&self) -> String {
        let controller = self.controller.borrow().clone();
        controller.text()
    }

    fn takes_edits(&self) -> bool {
        self.enabled.get() && !self.read_only.get()
    }

    fn has_focus(&self) -> bool {
        self.focus_node.borrow().has_primary_focus()
    }

    fn focus(&self) {
        // The request runs focus listeners: the node is held by no borrow.
        let node = Rc::clone(&self.focus_node.borrow());
        let _outcome = node.request_focus();
    }

    fn form(&self) -> Option<AutofillFormId> {
        (self.form.borrow().as_ref()).map(|form| form.autofill_form(&self.input))
    }
}

/// A field's offer to the system, held while the field names what it may be
/// filled with.
#[derive(Default)]
pub(super) struct FieldAutofill {
    form: Rc<RefCell<Option<FormHandle>>>,
    offer: Option<AutofillOffer>,
}

/// The parts of a mounted field its offer reads.
pub(super) struct AutofillParts<'a> {
    pub(super) handle: Option<&'a TextInputHandle>,
    pub(super) store: Option<&'a Rc<EditableTextStore>>,
    pub(super) controller: &'a Rc<RefCell<TextEditingController>>,
    pub(super) focus_node: &'a Rc<RefCell<Rc<FocusNode>>>,
    pub(super) enabled: &'a Rc<Cell<bool>>,
    pub(super) read_only: &'a Rc<Cell<bool>>,
}

impl FieldAutofill {
    /// The field stands in the form around `ctx` now.
    pub(super) fn follow_form(&self, ctx: &dyn LifecycleContext) {
        let form = Form::maybe_of(ctx);
        let before = self.form.replace(form);
        drop(before);
    }

    /// Offer the field while it is `wanted`, and no longer.
    pub(super) fn follow(&mut self, wanted: bool, parts: &AutofillParts<'_>) {
        if !wanted {
            self.withdraw();
            return;
        }
        if self.offer.is_some() {
            return;
        }
        let (Some(handle), Some(store)) = (parts.handle, parts.store) else {
            return;
        };
        let source = Rc::new(FillableEditableText {
            input: handle.clone(),
            store: Rc::clone(store),
            controller: Rc::clone(parts.controller),
            focus_node: Rc::clone(parts.focus_node),
            enabled: Rc::clone(parts.enabled),
            read_only: Rc::clone(parts.read_only),
            form: Rc::clone(&self.form),
        });
        match handle.offer_autofill(source) {
            Ok(offer) => self.offer = Some(offer),
            Err(error) => {
                tracing::debug!(%error, "a field could not offer itself to be filled");
            }
        }
    }

    /// The field is gone, or is not to be filled any more.
    pub(super) fn withdraw(&mut self) {
        let offer = self.offer.take();
        drop(offer);
    }
}
