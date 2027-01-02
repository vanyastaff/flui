//! The fields of a presentation that the system may fill, whether or not
//! one of them has the focus (ADR-0647).
//!
//! A mounted field that says what it may be filled with offers itself
//! through [`TextInputHandle::offer_autofill`], and leaves as its
//! [`AutofillOffer`] drops. At each commit anchor, which every frame and
//! event ends with, the owner reads the offered fields and tells the
//! window's [`AutofillHost`] when what they show is not what it was told
//! last. A presentation that offers none reads nothing.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::Point;
use flui_platform::text::autofill::{
    AutofillFieldId, AutofillForm, AutofillFormId, AutofillTarget, FillableField, FillableForm,
};
use flui_platform::text::store::{
    LockGrant, LockTiming, OwnerCalls, PressTarget, Selection, TextStore, TextStoreEdit,
    TextStoreHost,
    utf16::{Utf16Offset, Utf16Range},
};

use super::{
    ClosePanic, TextInputError, TextInputHandle, TextInputOwner, close_host_call, close_retire,
};

/// A mounted text field, as autofill reaches it.
///
/// Called on the owner thread, with no borrow of the owner held.
pub trait AutofillSource {
    /// The field's store, which says what the field may be filled with and
    /// takes what it is filled with.
    fn store(&self) -> Rc<dyn TextStore>;

    /// What the field holds: the text its store refuses to read out of a
    /// protected field.
    fn text(&self) -> String;

    /// Whether the user may edit the field now.
    fn takes_edits(&self) -> bool;

    /// Whether the field has the focus.
    fn has_focus(&self) -> bool;

    /// Give the field the focus.
    fn focus(&self);

    /// The form the field stands in, `None` outside of any: such fields of a
    /// window are one form together.
    fn form(&self) -> Option<AutofillForm>;
}

/// What a presentation holds of its fields the system may fill.
#[derive(Default)]
pub(super) struct AutofillOffers {
    /// The offered fields, in the order they were offered.
    sources: RefCell<Vec<(AutofillFieldId, Rc<dyn AutofillSource>)>>,
    /// What the host was told last.
    told: RefCell<Vec<FillableForm>>,
    /// The host was told whom it fills fields through.
    has_target: Cell<bool>,
    /// The form of the fields that stand in none.
    formless: Cell<Option<AutofillFormId>>,
}

impl AutofillOffers {
    fn source(&self, field: AutofillFieldId) -> Option<Rc<dyn AutofillSource>> {
        (self.sources.borrow().iter())
            .find(|(id, _)| *id == field)
            .map(|(_, source)| Rc::clone(source))
    }

    fn is_idle(&self) -> bool {
        self.sources.borrow().is_empty() && self.told.borrow().is_empty()
    }

    /// The form of the fields that stand in none: one until the last of them
    /// leaves, so that a later page's fields are another form.
    fn formless(&self) -> AutofillForm {
        let id = self.formless.get().unwrap_or_else(AutofillFormId::mint);
        self.formless.set(Some(id));
        AutofillForm { id, submissions: 0 }
    }

    /// What the host was told last of `field`, and its form.
    fn told_of(&self, field: AutofillFieldId) -> Option<(AutofillForm, FillableField)> {
        let told = self.told.borrow();
        told.iter().find_map(|form| {
            let known = form.fields.iter().find(|known| known.id == field)?;
            Some((form.form, known.clone()))
        })
    }
}

/// A field's offer to be filled, withdrawn as it drops.
#[must_use = "the field is offered for as long as this is kept"]
pub struct AutofillOffer {
    owner: Weak<TextInputOwner>,
    field: AutofillFieldId,
}

impl std::fmt::Debug for AutofillOffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AutofillOffer")
            .field("field", &self.field)
            .finish_non_exhaustive()
    }
}

impl Drop for AutofillOffer {
    fn drop(&mut self) {
        let Some(owner) = self.owner.upgrade() else {
            return;
        };
        // The source drops with nothing borrowed: it may be the last holder
        // of the field's controller.
        let withdrawn = {
            let mut sources = owner.autofill.sources.borrow_mut();
            (sources.iter().position(|(id, _)| *id == self.field)).map(|at| sources.remove(at))
        };
        drop(withdrawn);
    }
}

impl TextInputHandle {
    /// Offer `source` to the system to fill, for as long as the answer is
    /// kept. Its store takes edits under this presentation's commit gate
    /// from now on, as a focused field's does.
    ///
    /// # Errors
    ///
    /// [`TextInputError::Closed`] or [`TextInputError::OwnerGone`] once the
    /// presentation is closing or gone.
    pub fn offer_autofill(
        &self,
        source: Rc<dyn AutofillSource>,
    ) -> Result<AutofillOffer, TextInputError> {
        let owner = self.owner()?;
        owner.ensure_open()?;
        source.store().set_commit_gate(owner.gate.clone());
        let field = AutofillFieldId::mint();
        owner.autofill.sources.borrow_mut().push((field, source));
        Ok(AutofillOffer {
            owner: Rc::downgrade(&owner),
            field,
        })
    }
}

impl TextInputOwner {
    /// Run what waits in the stores of the offered fields, and tell the
    /// window's autofill host of the fields when they are not what it was
    /// told last, inside `calls`.
    pub(super) fn tell_autofill(&self, calls: &mut OwnerCalls) {
        if self.autofill.is_idle() || self.ensure_open().is_err() {
            return;
        }
        let Some(host) = self.pull_host().and_then(|host| host.autofill()) else {
            return;
        };
        let sources = self.autofill.sources.borrow().clone();
        let mut forms: Vec<FillableForm> = Vec::new();
        let mut has_formless = false;
        for (id, source) in &sources {
            let (form, field) =
                match calls.run_parking(&self.gate, || self.fillable(*id, &**source)) {
                    Some(Some(shown)) => shown,
                    Some(None) => continue,
                    // The application's code behind it failed: the host keeps
                    // what it was told.
                    None => match self.autofill.told_of(*id) {
                        Some((form, field)) => (Some(form), field),
                        None => continue,
                    },
                };
            has_formless |= form.is_none_or(|form| Some(form.id) == self.autofill.formless.get());
            let form = form.unwrap_or_else(|| self.autofill.formless());
            match forms.iter_mut().find(|known| known.form.id == form.id) {
                Some(known) => known.fields.push(field),
                None => forms.push(FillableForm {
                    form,
                    fields: vec![field],
                }),
            }
        }
        if !has_formless {
            self.autofill.formless.set(None);
        }
        for (_, source) in sources {
            calls.retire(source);
        }
        // A frame a grant began, or a close, has an anchor or an end of its own.
        if self.is_transaction_open()
            || self.ensure_open().is_err()
            || *self.autofill.told.borrow() == forms
        {
            return;
        }
        self.autofill.told.borrow_mut().clone_from(&forms);
        if !self.autofill.has_target.replace(true) {
            let target: Weak<dyn AutofillTarget> = self.this.clone();
            calls.run_parking(&self.gate, || host.set_target(Some(target)));
        }
        calls.run_parking(&self.gate, || host.show_forms(&forms));
    }

    /// What `source` shows now, and its form; `None` while it is not to be
    /// filled.
    fn fillable(
        &self,
        id: AutofillFieldId,
        source: &dyn AutofillSource,
    ) -> Option<(Option<AutofillForm>, FillableField)> {
        let store = source.store();
        if store.pending_grants() > 0 {
            let _ran = store.run_deferred_grants();
        }
        let status = store.status();
        let content = status.text_input.autofill?;
        if !source.takes_edits() {
            return None;
        }
        let shown = match store.read_now(|session| session.visible_bounds()) {
            Ok(shown) => shown.ok().flatten(),
            // The store is busy: the field stands where it stood.
            Err(_) => (self.autofill.told_of(id)).and_then(|(_, field)| field.shown),
        };
        let field = FillableField {
            id,
            content,
            protected: status.protected,
            focused: self.serves_store(&store),
            shown,
            text: source.text(),
        };
        Some((source.form(), field))
    }

    /// Whether `store` is the one the input method serves now.
    fn serves_store(&self, store: &Rc<dyn TextStore>) -> bool {
        (self.state.borrow().active.as_ref())
            .is_some_and(|active| Rc::ptr_eq(&active.client.store, store))
    }

    /// The presentation closes: `host` forgets its fields, and each is let
    /// go of.
    pub(super) fn close_autofill(&self, host: &dyn TextStoreHost, failure: &mut ClosePanic) {
        if self.autofill.has_target.replace(false)
            && let Some(host) = host.autofill()
        {
            close_host_call(&self.gate, failure, || host.set_target(None));
        }
        self.autofill.told.borrow_mut().clear();
        let sources = self.autofill.sources.take();
        for (_, source) in sources {
            close_retire(&self.gate, failure, source);
        }
    }

    /// Run `call` on the offered `field` as an entry of the platform: a
    /// failure of the application's code behind it is raised once it
    /// returned.
    fn on_field<R>(
        &self,
        field: AutofillFieldId,
        call: impl FnOnce(&dyn AutofillSource) -> R,
    ) -> Option<R> {
        self.ensure_open().ok()?;
        let source = self.autofill.source(field)?;
        let mut calls = OwnerCalls::new();
        let answer = calls.run_parking(&self.gate, || call(&*source));
        calls.retire(source);
        calls.resume();
        answer
    }
}

impl AutofillTarget for TextInputOwner {
    /// The edit waits for the anchor while a frame is open, as an input
    /// method's does.
    fn fill(&self, field: AutofillFieldId, text: &str) {
        let text = text.to_owned();
        self.on_field(field, |source| {
            if !source.takes_edits() {
                return;
            }
            let grant = LockGrant::read_write(move |session| replace_all(session, &text));
            if let Err(error) = source.store().request_lock(grant, LockTiming::Async) {
                tracing::debug!(%error, "a field refused what the system filled it with");
            }
        });
    }

    fn focus(&self, field: AutofillFieldId) -> bool {
        self.on_field(field, |source| {
            if source.takes_edits() && !source.has_focus() {
                source.focus();
            }
            source.has_focus()
        })
        .unwrap_or(false)
    }

    fn text(&self, field: AutofillFieldId) -> Option<String> {
        self.on_field(field, |source| source.text())
    }

    fn takes_press(&self, field: AutofillFieldId, point: Point<f64>) -> bool {
        self.on_field(field, |source| {
            matches!(
                source.store().press_target_at(point),
                Ok(PressTarget::Field)
            )
        })
        .unwrap_or(false)
    }
}

/// Replace all that `session` holds with `text`, the caret after it.
fn replace_all(session: &mut dyn TextStoreEdit, text: &str) {
    let _ = session.set_composition(None);
    let all = Utf16Range::try_new(Utf16Offset::ZERO, session.document_len())
        .expect("BUG: a document starts before it ends");
    if let Err(error) = session.replace(all, text) {
        tracing::debug!(%error, "a field refused what the system filled it with");
        return;
    }
    let _ = session.set_selection(Selection::collapsed(session.document_len()));
}
