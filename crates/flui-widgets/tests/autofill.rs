//! The fields a window offers the system's password manager
//! ([`TextInputOptions::autofill`]): told whether or not one has the focus,
//! filled as the user types, grouped by their [`Form`].

use std::cell::RefCell;
use std::rc::Rc;

use flui_foundation::geometry::Point;
use flui_interaction::focus::FocusNode;
use flui_platform::text::autofill::{AutofillTarget, FillableField};
use flui_platform::text::store::{Autofill, TextInputOptions};
use flui_testing::scenario::Tester;
use flui_testing::text_store_host::RecordingAutofill;
use flui_view::{IntoView, ViewExt};
use flui_widgets::{
    ColoredBox, Column, EditableText, Form, FormHandle, SizedBox, Stack, TextEditingController,
};

use crate::common::{SignalProbe, named_field, served};

/// A user name and a password, as a sign-in page holds them.
#[derive(Clone)]
struct SignIn {
    name: TextEditingController,
    password: TextEditingController,
    name_node: Rc<FocusNode>,
    password_node: Rc<FocusNode>,
    /// What the application heard change.
    heard: Rc<RefCell<Vec<String>>>,
    form: FormHandle,
}

impl SignIn {
    fn new() -> Self {
        Self {
            name: TextEditingController::new(),
            password: TextEditingController::new(),
            name_node: FocusNode::with_debug_label("name"),
            password_node: FocusNode::with_debug_label("password"),
            heard: Rc::default(),
            form: FormHandle::new(),
        }
    }

    fn name_field(&self) -> EditableText {
        let heard = Rc::clone(&self.heard);
        EditableText::new(self.name.clone(), Rc::clone(&self.name_node))
            .text_input(TextInputOptions::TEXT.autofill(Autofill::Username))
            .on_changed(move |_, text| heard.borrow_mut().push(text.to_owned()))
    }

    fn password_field(&self) -> EditableText {
        let heard = Rc::clone(&self.heard);
        EditableText::new(self.password.clone(), Rc::clone(&self.password_node))
            .obscure_text(true)
            .text_input(TextInputOptions::TEXT.autofill(Autofill::CurrentPassword))
            .on_changed(move |_, text| heard.borrow_mut().push(text.to_owned()))
    }

    fn fields(&self) -> impl IntoView {
        Column::new((
            named_field(SizedBox::new(200.0, 30.0).child(self.name_field())),
            named_field(SizedBox::new(200.0, 30.0).child(self.password_field())),
        ))
    }

    fn page(&self) -> Form {
        Form::new(self.fields()).handle(self.form.clone())
    }
}

fn autofill(t: &mut Tester) -> Rc<RecordingAutofill> {
    Rc::clone(t.platform().text_services().recording_autofill())
}

fn target(autofill: &RecordingAutofill) -> Rc<dyn AutofillTarget> {
    autofill.target().expect("the window said whom to fill")
}

fn field(autofill: &RecordingAutofill, content: Autofill) -> FillableField {
    autofill.field(content).expect("the field is offered")
}

#[test]
fn both_fields_of_a_form_are_offered_before_either_has_the_focus() {
    let page = SignIn::new();
    let mut t = served(page.page());
    let autofill = autofill(&mut t);

    let forms = autofill.forms();
    assert_eq!(forms.len(), 1, "one form: {forms:?}");
    let contents: Vec<_> = forms[0].fields.iter().map(|field| field.content).collect();
    assert_eq!(contents, [Autofill::Username, Autofill::CurrentPassword]);
    let (name, password) = (&forms[0].fields[0], &forms[0].fields[1]);
    assert!(!name.protected && password.protected);
    assert!(!name.focused && !password.focused);
    let (above, below) = (name.shown.expect("shown"), password.shown.expect("shown"));
    assert!(above.origin.y < below.origin.y, "{above:?} {below:?}");

    let told = autofill.times_told();
    t.pump();
    t.pump();
    assert_eq!(autofill.times_told(), told, "nothing changed");
    t.finish();
}

#[test]
fn a_fill_edits_both_fields_as_typing_does_and_moves_no_focus() {
    let page = SignIn::new();
    page.name.set_text("old");
    let mut t = served(page.page());
    let autofill = autofill(&mut t);
    let _ = page.name_node.request_focus();
    t.pump();
    assert!(field(&autofill, Autofill::Username).focused);

    let fills = target(&autofill);
    fills.fill(field(&autofill, Autofill::Username).id, "ada");
    fills.fill(field(&autofill, Autofill::CurrentPassword).id, "hunter2");
    t.pump();

    assert_eq!(page.name.text(), "ada");
    assert_eq!(page.password.text(), "hunter2");
    assert_eq!(*page.heard.borrow(), ["ada", "hunter2"]);
    assert!(page.name_node.has_primary_focus());
    let password = field(&autofill, Autofill::CurrentPassword);
    assert_eq!(password.text, "hunter2", "what a manager saves");
    assert_eq!(fills.text(password.id).as_deref(), Some("hunter2"));
    t.finish();
}

#[test]
fn a_saved_form_is_sent_as_it_was_and_a_removed_one_is_gone() {
    let page = SignIn::new();
    let shown = page.clone();
    let probe = SignalProbe::new(move |_| shown.page());
    let mut t = served(probe.view());
    let autofill = autofill(&mut t);
    let before = autofill.forms()[0].id;
    page.name.set_text("ada");
    page.password.set_text("hunter2");
    t.pump();
    assert_eq!(autofill.take_submitted(), []);

    // The press that signs in clears the password it took.
    probe
        .write(|ctx| {
            page.form.save(ctx)?;
            page.password.set_text("");
            Ok::<(), flui_view::EventContextError>(())
        })
        .expect("the form is mounted");
    t.pump();
    let sent = autofill.take_submitted();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(sent[0].id, before);
    let texts: Vec<_> = (sent[0].fields.iter()).map(|field| &*field.text).collect();
    assert_eq!(texts, ["ada", "hunter2"]);
    assert_eq!(field(&autofill, Autofill::CurrentPassword).text, "");

    t.replace_root(SizedBox::new(10.0, 10.0));
    t.pump();
    assert_eq!(autofill.forms(), []);

    t.replace_root(page.page());
    t.pump();
    let again = autofill.forms()[0].id;
    assert_ne!(again, before, "a form mounted anew is another form");
    assert_eq!(autofill.take_submitted(), []);
    t.finish();
}

#[test]
fn a_field_the_user_cannot_edit_is_not_offered() {
    let page = SignIn::new();
    let mut t = served(Column::new((
        named_field(page.name_field().read_only(true)),
        named_field(page.password_field()),
    )));
    let autofill = autofill(&mut t);
    assert!(autofill.field(Autofill::Username).is_none());
    let password = field(&autofill, Autofill::CurrentPassword).id;

    t.replace_root(Column::new((
        named_field(page.name_field()),
        named_field(page.password_field().enabled(false)),
    )));
    t.pump();
    assert!(autofill.field(Autofill::Username).is_some());
    assert!(autofill.field(Autofill::CurrentPassword).is_none());
    let fills = target(&autofill);
    fills.fill(password, "late");
    assert!(!fills.focus(password));
    t.pump();
    assert_eq!(page.password.text(), "", "a late answer edits nothing");
    t.finish();
}

#[test]
fn fields_in_no_form_are_one_form_together() {
    let (first, second) = (SignIn::new(), SignIn::new());
    let mut t = served(Column::new((
        first.fields().into_view().boxed(),
        second.page().boxed(),
    )));
    let autofill = autofill(&mut t);
    let sizes: Vec<_> = (autofill.forms().iter())
        .map(|form| form.fields.len())
        .collect();
    assert_eq!(sizes, [2, 2]);
    t.finish();
}

#[test]
fn a_press_on_what_covers_a_field_is_not_the_fields() {
    let page = SignIn::new();
    let mut t = served(named_field(page.name_field()));
    let autofill = autofill(&mut t);
    let name = field(&autofill, Autofill::Username);
    let inside = Point::new(name.shown.expect("shown").origin.x + 3.0, 5.0);
    assert!(target(&autofill).takes_press(name.id, inside));

    t.replace_root(Stack::new((
        named_field(page.name_field()),
        SizedBox::new(300.0, 100.0).child(ColoredBox::new(flui_painting::styling::Color::RED)),
    )));
    t.pump();
    let name = field(&autofill, Autofill::Username);
    assert!(!target(&autofill).takes_press(name.id, inside));
    t.finish();
}

#[test]
fn the_system_gives_a_field_the_focus() {
    let page = SignIn::new();
    let mut t = served(page.page());
    let autofill = autofill(&mut t);
    let password = field(&autofill, Autofill::CurrentPassword).id;
    assert!(target(&autofill).focus(password));
    t.pump();
    assert!(page.password_node.has_primary_focus());
    assert!(field(&autofill, Autofill::CurrentPassword).focused);
    t.finish();
}
