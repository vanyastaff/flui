//! A presentation's text-input owner telling the window's autofill of the
//! fields offered to it, and filling them (ADR-0647).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::panic::catch;
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    AutofillOffer, AutofillSource, TextInputBackend, TextInputClient, TextInputError,
    TextInputOwner,
};
use flui_platform::text::autofill::{
    AutofillFormId, AutofillHost, AutofillTarget, FillableField, FillableForm,
};
use flui_platform::text::store::utf16::{Utf16Offset, Utf16Range};
use flui_platform::text::store::{
    Autofill, CompositionEnd, TextInputOptions, TextStore, TextStoreHost, TextStoreHostError,
};

/// A window's text input whose autofill keeps what it was told.
#[derive(Default)]
struct Window {
    autofill: Rc<Told>,
}

#[derive(Default)]
struct Told {
    target: RefCell<Option<Weak<dyn AutofillTarget>>>,
    forms: RefCell<Vec<Vec<FillableForm>>>,
    /// What each sent form held.
    submitted: RefCell<Vec<Vec<String>>>,
    /// Run inside the next telling.
    inside: RefCell<Option<Box<dyn FnOnce()>>>,
}

impl Told {
    fn last(&self) -> Vec<FillableField> {
        let forms = self.forms.borrow();
        let last = forms.last().expect("the host was told");
        last.iter().flat_map(|form| form.fields.clone()).collect()
    }

    fn texts(&self) -> Vec<String> {
        self.last().into_iter().map(|field| field.text).collect()
    }

    fn times(&self) -> usize {
        self.forms.borrow().len()
    }

    fn target(&self) -> Option<Rc<dyn AutofillTarget>> {
        self.target.borrow().as_ref()?.upgrade()
    }
}

impl AutofillHost for Told {
    fn set_target(&self, target: Option<Weak<dyn AutofillTarget>>) {
        *self.target.borrow_mut() = target;
    }

    fn show_forms(&self, forms: &[FillableForm]) {
        self.forms.borrow_mut().push(forms.to_vec());
        let inside = self.inside.borrow_mut().take();
        if let Some(inside) = inside {
            inside();
        }
    }

    fn submit_form(&self, form: &FillableForm) {
        let texts = form.fields.iter().map(|field| field.text.clone());
        self.submitted.borrow_mut().push(texts.collect());
    }
}

impl TextStoreHost for Window {
    fn focus_store(&self, _: Option<Rc<dyn TextStore>>) {}

    fn complete_composition(
        &self,
        _: &Rc<dyn TextStore>,
    ) -> Result<CompositionEnd, TextStoreHostError> {
        Ok(CompositionEnd::Committed)
    }

    fn show_keyboard(&self, _: &Rc<dyn TextStore>) {}

    fn autofill(&self) -> Option<Rc<dyn AutofillHost>> {
        Some(Rc::clone(&self.autofill) as Rc<dyn AutofillHost>)
    }
}

/// A mounted field.
struct Field {
    store: Rc<InMemoryTextStore>,
    /// Its text cannot be read: the application's code behind it fails.
    fails: Cell<bool>,
    /// The user may not edit it.
    locked: Cell<bool>,
    /// How often it was asked to take the focus.
    focuses: Cell<usize>,
    form: Cell<Option<AutofillFormId>>,
}

impl Field {
    fn new(content: Autofill, text: &str) -> Rc<Self> {
        let store = InMemoryTextStore::new(text);
        store.set_text_input(TextInputOptions::TEXT.autofill(content));
        Rc::new(Self {
            store,
            fails: Cell::new(false),
            locked: Cell::new(false),
            focuses: Cell::new(0),
            form: Cell::new(None),
        })
    }
}

impl AutofillSource for Field {
    fn store(&self) -> Rc<dyn TextStore> {
        Rc::clone(&self.store) as Rc<dyn TextStore>
    }

    fn text(&self) -> String {
        assert!(!self.fails.get(), "the field's text failed");
        self.store.text()
    }

    fn takes_edits(&self) -> bool {
        !self.locked.get()
    }

    fn has_focus(&self) -> bool {
        self.focuses.get() > 0
    }

    fn focus(&self) {
        self.focuses.set(self.focuses.get() + 1);
    }

    fn form(&self) -> Option<AutofillFormId> {
        self.form.get()
    }
}

/// An owner, what its window's autofill heard, and two offered fields.
struct SignIn {
    owner: Rc<TextInputOwner>,
    told: Rc<Told>,
    name: Rc<Field>,
    password: Rc<Field>,
    offers: RefCell<Vec<AutofillOffer>>,
}

impl SignIn {
    fn offered() -> Rc<Self> {
        let window = Rc::new(Window::default());
        let told = Rc::clone(&window.autofill);
        let owner = TextInputOwner::new(TextInputBackend::Pull(window));
        let name = Field::new(Autofill::Username, "ada");
        let password = Field::new(Autofill::CurrentPassword, "");
        let offers = [&name, &password].map(|field| {
            let source = Rc::clone(field) as Rc<dyn AutofillSource>;
            (owner.handle().offer_autofill(source)).expect("an open presentation")
        });
        Rc::new(Self {
            owner,
            told,
            name,
            password,
            offers: RefCell::new(offers.into()),
        })
    }
}

fn all_of(store: &InMemoryTextStore) -> Utf16Range {
    let end = Utf16Offset::new(store.text().encode_utf16().count());
    Utf16Range::try_new(Utf16Offset::ZERO, end).expect("a text starts before it ends")
}

#[test]
fn the_fields_are_told_at_the_anchor_and_again_only_after_a_change() {
    let page = SignIn::offered();
    assert_eq!(page.told.times(), 0, "an offer alone tells nothing");
    page.owner.run_deferred_grants();
    page.owner.run_deferred_grants();
    assert_eq!(page.told.times(), 1);
    assert_eq!(page.told.texts(), ["ada", ""]);

    page.offers.borrow_mut().pop();
    page.owner.run_deferred_grants();
    assert_eq!(page.told.texts(), ["ada"]);
    page.offers.borrow_mut().clear();
    page.owner.run_deferred_grants();
    assert_eq!(page.told.last(), [], "the last field left");
    page.owner.run_deferred_grants();
    assert_eq!(page.told.times(), 3);
}

#[test]
fn a_fill_inside_a_frame_waits_for_its_end() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let password = page.told.last()[1].id;
    let target = page.told.target().expect("the host was given the window");

    page.owner.set_transaction_open(true);
    target.fill(password, "hunter2");
    page.owner.run_deferred_grants();
    assert_eq!(page.password.store.text(), "", "the frame reads one text");
    page.owner.set_transaction_open(false);
    page.owner.run_deferred_grants();
    assert_eq!(page.password.store.text(), "hunter2");
    assert_eq!(page.told.texts(), ["ada", "hunter2"]);
}

#[test]
fn a_field_that_fails_stays_as_told_and_the_others_are_told() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    page.name.fails.set(true);
    let target = page.told.target().expect("the host was given the window");
    target.fill(page.told.last()[1].id, "hunter2");

    let anchor = catch(|| page.owner.run_deferred_grants());
    assert!(anchor.is_err(), "the failure is the application's to see");
    assert_eq!(page.told.texts(), ["ada", "hunter2"]);
    page.name.fails.set(false);
    page.owner.run_deferred_grants();
    assert_eq!(page.told.times(), 2, "nothing else changed");
}

#[test]
fn a_host_may_end_an_offer_while_it_is_told() {
    let page = SignIn::offered();
    let inside = Rc::clone(&page);
    *page.told.inside.borrow_mut() = Some(Box::new(move || inside.offers.borrow_mut().clear()));
    page.owner.run_deferred_grants();
    page.owner.run_deferred_grants();
    assert_eq!(page.told.last(), []);
}

#[test]
fn a_closed_presentation_offers_nothing_and_lets_its_fields_go() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let password = page.told.last()[1].id;
    let target = page.told.target().expect("the host was given the window");
    page.owner.close();

    assert!(page.told.target().is_none(), "the host forgets the window");
    target.fill(password, "late");
    assert_eq!(target.text(password), None);
    assert!(!target.focus(password));
    assert_eq!(page.password.store.text(), "");
    assert_eq!(
        Rc::strong_count(&page.password),
        1,
        "no one keeps the field"
    );
    let late = page
        .owner
        .handle()
        .offer_autofill(Rc::clone(&page.name) as Rc<dyn AutofillSource>);
    assert!(matches!(late, Err(TextInputError::Closed)));
}

#[test]
fn a_sent_form_is_told_as_it_was_read_before_what_it_shows_next() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let form = page.told.forms.borrow()[0][0].id;
    let handle = page.owner.handle();
    let read = handle.read_autofill_form(form).expect("the form is shown");
    page.name.store.app_replace(all_of(&page.name.store), "");
    read.submit();
    // Sent once, though the same press sends it again after the clear.
    handle.read_autofill_form(form).expect("shown").submit();
    // The page goes in the same event.
    page.offers.borrow_mut().clear();
    let inside = Rc::clone(&page.told);
    *page.told.inside.borrow_mut() = Some(Box::new(move || {
        assert_eq!(*inside.submitted.borrow(), [["ada", ""]], "sent, then gone");
    }));
    page.owner.run_deferred_grants();
    page.owner.run_deferred_grants();
    assert_eq!(page.told.last(), []);
    assert_eq!(page.told.submitted.borrow().len(), 1);
    assert!(handle.read_autofill_form(form).is_none());
}

#[test]
fn a_later_page_of_fields_in_no_form_is_another_form() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let form = |page: &SignIn| page.told.forms.borrow().last().expect("told")[0].id;
    let first = form(&page);
    page.offers.borrow_mut().pop();
    page.owner.run_deferred_grants();
    assert_eq!(form(&page), first, "a field of it is left");

    let code = Field::new(Autofill::OneTimeCode, "") as Rc<dyn AutofillSource>;
    let code = (page.owner.handle().offer_autofill(code)).expect("open");
    // Both pages change hands in one frame.
    *page.offers.borrow_mut() = vec![code];
    page.owner.run_deferred_grants();
    assert_ne!(form(&page), first);
}

#[test]
fn the_fields_are_told_again_once_a_store_was_given() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let handle = page.owner.handle();
    let store = Rc::clone(&page.name.store) as Rc<dyn TextStore>;
    let token = (handle.attach(TextInputClient::new(Rc::clone(&store)))).expect("open");
    page.owner.run_deferred_grants();
    let focused = (page.told.last().iter().map(|field| field.focused)).collect::<Vec<_>>();
    assert_eq!(focused, [true, false]);
    let told = page.told.times();
    // The focus goes and comes back within one event: the host was given the
    // store anew, and nothing it was told of changed.
    let _left = handle.detach(token).expect("open");
    let _token = handle.attach(TextInputClient::new(store)).expect("open");
    page.owner.run_deferred_grants();
    assert_eq!(page.told.times(), told + 1);
    page.owner.run_deferred_grants();
    assert_eq!(page.told.times(), told + 1);
}

#[test]
fn the_host_reads_a_field_and_gives_it_the_focus_once() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let name = page.told.last()[0].id;
    let target = page.told.target().expect("the host was given the window");
    assert_eq!(target.text(name).as_deref(), Some("ada"));
    assert!(target.focus(name));
    assert!(target.focus(name));
    assert_eq!(page.name.focuses.get(), 1, "it has the focus already");
}

#[test]
fn a_field_the_user_may_not_edit_is_not_told_filled_or_focused() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let name = page.told.last()[0].id;
    let target = page.told.target().expect("the host was given the window");
    page.name.locked.set(true);
    target.fill(name, "eve");
    assert!(!target.focus(name));
    page.owner.run_deferred_grants();
    assert_eq!(page.name.store.text(), "ada");
    assert_eq!(page.told.texts(), [""], "the password alone is told");
}

#[test]
fn a_field_that_fails_stays_in_its_form() {
    let page = SignIn::offered();
    let form = AutofillFormId::mint();
    page.name.form.set(Some(form));
    page.owner.run_deferred_grants();
    let before = page.told.forms.borrow()[0].clone();
    assert_eq!(before[0].id, form);
    assert_ne!(before[1].id, form, "the password stands in none");

    page.name.fails.set(true);
    page.password
        .store
        .app_replace(all_of(&page.password.store), "x");
    assert!(catch(|| page.owner.run_deferred_grants()).is_err());
    let forms = page.told.forms.borrow();
    let after: Vec<_> = (forms.last().expect("told").iter())
        .map(|form| form.id)
        .collect();
    assert_eq!(after, [before[0].id, before[1].id]);
}

#[test]
fn a_form_is_read_as_its_fields_are_and_not_as_it_was_told() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let form = page.told.forms.borrow()[0][0].id;
    page.name.store.app_replace(all_of(&page.name.store), "eve");
    let handle = page.owner.handle();
    handle.read_autofill_form(form).expect("shown").submit();
    page.owner.run_deferred_grants();
    assert_eq!(*page.told.submitted.borrow(), [["eve", ""]]);
}

#[test]
fn a_form_sent_with_nothing_changed_is_submitted() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let form = page.told.forms.borrow()[0][0].id;
    let handle = page.owner.handle();
    handle.read_autofill_form(form).expect("shown").submit();
    page.owner.run_deferred_grants();
    assert_eq!(*page.told.submitted.borrow(), [["ada", ""]]);
}

#[test]
fn a_field_that_joins_those_in_no_form_is_of_their_form() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let code = Field::new(Autofill::OneTimeCode, "") as Rc<dyn AutofillSource>;
    let _code = (page.owner.handle().offer_autofill(code)).expect("open");
    page.owner.run_deferred_grants();
    let forms = page.told.forms.borrow();
    assert_eq!(forms[1].len(), 1);
    assert_eq!(forms[1][0].id, forms[0][0].id);
    assert_eq!(forms[1][0].fields.len(), 3);
}

#[test]
fn a_field_that_left_answers_nothing() {
    let page = SignIn::offered();
    page.owner.run_deferred_grants();
    let password = page.told.last()[1].id;
    let target = page.told.target().expect("the host was given the window");
    page.offers.borrow_mut().pop();
    target.fill(password, "late");
    assert_eq!(target.text(password), None);
    assert!(!target.focus(password));
    assert_eq!(page.password.store.text(), "");
}
