//! A recording pull-model host (ADR-0135): what a headless window offers in
//! place of the Win32 text services.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_platform::text::autofill::{AutofillHost, AutofillTarget, FillableField, FillableForm};
use flui_platform::text::store::{
    Autofill, CompositionEnd, SelectionUi, TextStore, TextStoreHost, TextStoreHostError,
};
use flui_platform::{Unsupported, UnsupportedReason};

/// One call a presentation made on its [`RecordingTextStoreHost`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum StoreHostCall {
    /// `focus_store(Some(_))`: a field's store now takes input.
    Focus,
    /// `focus_store(None)`: no field does.
    Unfocus,
    /// `complete_composition(store)`, whatever the answer.
    CompleteComposition,
    /// `show_keyboard(store)` for the focused store: a tap on its field
    /// asked for the soft keyboard.
    ShowKeyboard,
}

/// A [`TextStoreHost`] that records every call and serves the focused store
/// the way a text service would.
///
/// Ending a composition commits it with a synchronous read-write lock on the
/// focused store, as a text service terminating its composition edits the
/// document; when the store refuses that lock (the frame transaction is
/// open, or a lock is held) it answers [`CompositionEnd::Abandoned`], as the
/// Win32 text services do. A store other than the focused one answers
/// [`TextStoreHostError::NotFocused`]. It also records a call that arrives while
/// another is running, which the presentation's owner must never make.
#[derive(Default)]
pub struct RecordingTextStoreHost {
    calls: RefCell<Vec<StoreHostCall>>,
    focused: RefCell<Option<Rc<dyn TextStore>>>,
    depth: Cell<u32>,
    nested: Cell<bool>,
    unavailable: Cell<bool>,
    puts_off: Cell<bool>,
    /// The host's one answer for its life.
    selection_ui: SelectionUi,
    autofill: Rc<RecordingAutofill>,
}

impl std::fmt::Debug for RecordingTextStoreHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingTextStoreHost")
            .field("calls", &self.calls.borrow())
            .field("focused", &self.focused.borrow().is_some())
            .finish_non_exhaustive()
    }
}

impl RecordingTextStoreHost {
    /// A host with no focused store and nothing recorded.
    #[must_use]
    pub fn new() -> Rc<Self> {
        Rc::new(Self::default())
    }

    /// A host that answers [`TextStoreHost::selection_ui`] with `ui` for its
    /// life, as iOS's host answers [`SelectionUi::Platform`].
    #[must_use]
    pub fn with_selection_ui(ui: SelectionUi) -> Rc<Self> {
        Rc::new(Self {
            selection_ui: ui,
            ..Self::default()
        })
    }

    /// Every call, in the order it arrived.
    #[must_use]
    pub fn calls(&self) -> Vec<StoreHostCall> {
        self.calls.borrow().clone()
    }

    /// The store the last focus call named.
    #[must_use]
    pub fn focused_store(&self) -> Option<Rc<dyn TextStore>> {
        self.focused.borrow().clone()
    }

    /// Whether any call arrived while another was still running.
    #[must_use]
    pub fn was_reentered(&self) -> bool {
        self.nested.get()
    }

    /// From now on, answer completions with
    /// [`TextStoreHostError::Unsupported`] (`NoWindow`), as a window whose text services
    /// shut down does.
    pub fn shut_down(&self) {
        self.unavailable.set(true);
    }

    /// From now on, answer completions with [`CompositionEnd::Deferred`] and never end one, as a host asked
    /// from inside its own call into the store does until that call returns.
    pub fn put_completions_off(&self) {
        self.puts_off.set(true);
    }

    /// The window's autofill.
    #[must_use]
    pub fn recording_autofill(&self) -> &Rc<RecordingAutofill> {
        &self.autofill
    }

    fn enter(&self, call: StoreHostCall) -> Depth<'_> {
        if self.depth.get() > 0 {
            self.nested.set(true);
        }
        self.calls.borrow_mut().push(call);
        self.depth.set(self.depth.get() + 1);
        Depth(&self.depth)
    }
}

struct Depth<'a>(&'a Cell<u32>);

impl Drop for Depth<'_> {
    fn drop(&mut self) {
        self.0.set(self.0.get() - 1);
    }
}

impl TextStoreHost for RecordingTextStoreHost {
    fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
        let call = if store.is_some() {
            StoreHostCall::Focus
        } else {
            StoreHostCall::Unfocus
        };
        let _depth = self.enter(call);
        let previous = self.focused.replace(store);
        drop(previous);
    }

    fn complete_composition(
        &self,
        store: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        let _depth = self.enter(StoreHostCall::CompleteComposition);
        if self.unavailable.get() {
            return Err(Unsupported::new(UnsupportedReason::NoWindow).into());
        }
        let focused = self
            .focused
            .borrow()
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, store));
        if !focused {
            return Err(TextStoreHostError::NotFocused);
        }
        if self.puts_off.get() {
            return Ok(CompositionEnd::Deferred);
        }
        let committed = store.edit_now(|session| {
            if session.composition().is_some() {
                let _ = session.set_composition(None);
            }
        });
        Ok(match committed {
            Ok(()) => CompositionEnd::Committed,
            Err(_) => CompositionEnd::Abandoned,
        })
    }

    fn show_keyboard(&self, store: &Rc<dyn TextStore>) {
        let focused = self
            .focused
            .borrow()
            .as_ref()
            .is_some_and(|focused| Rc::ptr_eq(focused, store));
        if focused {
            let _depth = self.enter(StoreHostCall::ShowKeyboard);
        }
    }

    /// What the host was made with ([`RecordingTextStoreHost::with_selection_ui`]);
    /// the field's by default.
    fn selection_ui(&self) -> SelectionUi {
        self.selection_ui
    }

    fn autofill(&self) -> Option<Rc<dyn AutofillHost>> {
        Some(Rc::clone(&self.autofill) as Rc<dyn AutofillHost>)
    }
}

/// The system's autofill as a test plays it: it holds the forms the window
/// told it of last, and fills their fields.
#[derive(Default)]
pub struct RecordingAutofill {
    target: RefCell<Option<Weak<dyn AutofillTarget>>>,
    forms: RefCell<Vec<FillableForm>>,
    submitted: RefCell<Vec<FillableForm>>,
    told: Cell<usize>,
}

impl std::fmt::Debug for RecordingAutofill {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecordingAutofill")
            .field("forms", &self.forms.borrow())
            .finish_non_exhaustive()
    }
}

impl RecordingAutofill {
    /// The forms the window shows, as it told last.
    #[must_use]
    pub fn forms(&self) -> Vec<FillableForm> {
        self.forms.borrow().clone()
    }

    /// The first field that may be filled with `content`.
    #[must_use]
    pub fn field(&self, content: Autofill) -> Option<FillableField> {
        (self.forms.borrow().iter())
            .flat_map(|form| &form.fields)
            .find(|field| field.content == content)
            .cloned()
    }

    /// The forms the user sent since the last call, oldest first.
    #[must_use]
    pub fn take_submitted(&self) -> Vec<FillableForm> {
        self.submitted.take()
    }

    /// How often the window told of its forms.
    #[must_use]
    pub fn times_told(&self) -> usize {
        self.told.get()
    }

    /// Whom fields are filled through; `None` before the window told of a
    /// form, and once its content is gone.
    #[must_use]
    pub fn target(&self) -> Option<Rc<dyn AutofillTarget>> {
        self.target.borrow().as_ref()?.upgrade()
    }
}

impl AutofillHost for RecordingAutofill {
    fn set_target(&self, target: Option<Weak<dyn AutofillTarget>>) {
        if target.is_none() {
            self.forms.borrow_mut().clear();
        }
        *self.target.borrow_mut() = target;
    }

    fn show_forms(&self, forms: &[FillableForm]) {
        self.told.set(self.told.get() + 1);
        *self.forms.borrow_mut() = forms.to_vec();
    }

    fn submit_form(&self, form: &FillableForm) {
        self.submitted.borrow_mut().push(form.clone());
    }
}
