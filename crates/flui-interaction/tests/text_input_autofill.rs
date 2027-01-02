//! A presentation's text-input owner telling the window's autofill of the
//! fields offered to it, and filling them (ADR-0647).

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::panic::catch;
use flui_interaction::testing::InMemoryTextStore;
use flui_interaction::text_input::{
    AutofillOffer, AutofillSource, TextInputBackend, TextInputError, TextInputOwner,
};
use flui_platform::text::autofill::{
    AutofillForm, AutofillHost, AutofillTarget, FillableField, FillableForm,
};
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
}

impl Field {
    fn new(content: Autofill, text: &str) -> Rc<Self> {
        let store = InMemoryTextStore::new(text);
        store.set_text_input(TextInputOptions::TEXT.autofill(content));
        Rc::new(Self {
            store,
            fails: Cell::new(false),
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
        true
    }

    fn has_focus(&self) -> bool {
        false
    }

    fn focus(&self) {}

    fn form(&self) -> Option<AutofillForm> {
        None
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
    assert!(page.told.last().is_empty(), "the last field left");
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
