use flui_foundation::geometry::{Point, Size};

use super::*;

/// A sign-in page: a user name and a password, 30 logical pixels high.
struct Page {
    form: FillableForm,
    session: AutofillSession,
}

const NAME: usize = 0;
const PASSWORD: usize = 1;

impl Page {
    fn new() -> Self {
        let field = |content, top| FillableField {
            id: AutofillFieldId::mint(),
            content,
            protected: content == Autofill::CurrentPassword,
            focused: false,
            shown: Some(Bounds::new(Point::new(10.0, top), Size::new(100.5, 30.0))),
            text: String::new(),
        };
        let form = FillableForm {
            id: AutofillFormId::mint(),
            fields: vec![
                field(Autofill::Username, 20.0),
                field(Autofill::CurrentPassword, 60.0),
            ],
        };
        let mut page = Self {
            form,
            session: AutofillSession::default(),
        };
        let told = page.show();
        let shown = [NAME, PASSWORD].map(|field| AutofillNotice::Shown(page.id(field), true));
        assert_eq!(told, shown);
        page
    }

    fn show(&mut self) -> Vec<AutofillNotice> {
        self.session.show(std::slice::from_ref(&self.form), 2.0)
    }

    fn id(&self, field: usize) -> i32 {
        self.session.fields()[field].id
    }

    fn focus(&mut self, focused: Option<usize>) {
        for (at, field) in self.form.fields.iter_mut().enumerate() {
            field.focused = focused == Some(at);
        }
    }

    fn type_into(&mut self, field: usize, text: &str) {
        text.clone_into(&mut self.form.fields[field].text);
    }
}

#[test]
fn each_field_is_a_virtual_view_with_its_hint_and_its_place_in_pixels() {
    let mut page = Page::new();
    let [name, password] = page.session.fields() else {
        panic!("two fields");
    };
    assert_eq!((name.hint, password.hint), ("username", "password"));
    assert!(!name.concealed && password.concealed);
    assert_eq!(name.place, Some([20, 40, 221, 100]));
    assert_eq!(page.session.field(name.id), Some(page.form.fields[NAME].id));
    assert_eq!(page.session.field(-1), None);
    page.type_into(PASSWORD, "hunter2");
    page.show();
    assert!(!format!("{:?}", page.session).contains("hunter2"));
}

#[test]
fn the_user_goes_through_the_fields_and_the_sent_form_is_saved() {
    let mut page = Page::new();
    let (name, password) = (page.id(NAME), page.id(PASSWORD));
    page.focus(Some(NAME));
    assert_eq!(page.show(), [AutofillNotice::Entered(name)]);
    assert_eq!(page.show(), []);
    page.type_into(NAME, "ada");
    assert_eq!(page.show(), [AutofillNotice::Changed(name, "ada".into())]);
    page.focus(Some(PASSWORD));
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Exited(name),
            AutofillNotice::Entered(password)
        ]
    );

    // The press types the last letter, sends the form and clears the field.
    page.type_into(PASSWORD, "hunter2");
    let sent = page.form.clone();
    assert_eq!(
        page.session.submit(&sent),
        [
            AutofillNotice::Changed(password, "hunter2".into()),
            AutofillNotice::Commit
        ]
    );
    page.type_into(PASSWORD, "");
    // Nothing is asked over the offer to save.
    assert_eq!(
        page.show(),
        [AutofillNotice::Changed(password, String::new())]
    );
    // The page goes: it was offered already.
    assert_eq!(
        page.session.show(&[], 2.0),
        [
            AutofillNotice::Shown(name, false),
            AutofillNotice::Shown(password, false)
        ]
    );
}

#[test]
fn a_login_tried_again_is_followed_from_its_first_edit() {
    let mut page = Page::new();
    let password = page.id(PASSWORD);
    page.focus(Some(PASSWORD));
    page.show();
    let sent = page.form.clone();
    page.session.submit(&sent);
    assert_eq!(page.show(), []);
    page.type_into(PASSWORD, "h");
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Changed(password, "h".into()),
            AutofillNotice::Entered(password)
        ]
    );
    let sent = page.form.clone();
    assert_eq!(page.session.submit(&sent), [AutofillNotice::Commit]);
}

#[test]
fn a_form_that_leaves_is_saved_only_where_the_user_was_in_it() {
    let mut page = Page::new();
    let (name, password) = (page.id(NAME), page.id(PASSWORD));
    let hidden = [
        AutofillNotice::Shown(name, false),
        AutofillNotice::Shown(password, false),
    ];
    assert_eq!(page.session.show(&[], 2.0), hidden);
    let sent = page.form.clone();
    assert_eq!(page.session.submit(&sent), []);

    page.focus(Some(NAME));
    page.show();
    let mut left = vec![AutofillNotice::Exited(name)];
    left.extend(hidden);
    left.push(AutofillNotice::Commit);
    assert_eq!(page.session.show(&[], 2.0), left);
    assert_eq!(page.session.show(&[], 2.0), []);
}

#[test]
fn a_focused_field_out_of_view_is_entered_as_it_comes_into_view() {
    let mut page = Page::new();
    let name = page.id(NAME);
    let shown = page.form.fields[NAME].shown.take();
    page.focus(Some(NAME));
    assert_eq!(page.show(), [AutofillNotice::Shown(name, false)]);
    page.form.fields[NAME].shown = shown;
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Shown(name, true),
            AutofillNotice::Entered(name)
        ]
    );
    // Scrolled away with the focus it is left: the system may end its session then.
    page.form.fields[NAME].shown = None;
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Exited(name),
            AutofillNotice::Shown(name, false)
        ]
    );
    page.form.fields[NAME].shown = shown;
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Shown(name, true),
            AutofillNotice::Entered(name)
        ]
    );
}

#[test]
fn a_place_android_cannot_count_is_no_place() {
    let at =
        |x: f64, width: f64| pixels(Bounds::new(Point::new(x, 0.0), Size::new(width, 10.0)), 1.0);
    assert_eq!(at(0.0, 5.0), Some([0, 0, 5, 10]));
    assert_eq!(at(1e12, 5.0), None);
    assert_eq!(at(f64::NAN, 5.0), None);
    assert_eq!(at(0.0, 0.0), None);
    let tall = |y: f64, height: f64| {
        pixels(
            Bounds::new(Point::new(0.0, y), Size::new(10.0, height)),
            1.0,
        )
    };
    assert_eq!(tall(5.0, 0.0), None);
    assert_eq!(tall(-1e12, 5.0), None);
    assert_eq!(tall(0.0, 1e12), None);
    assert_eq!(at(0.0, 1e12), None);
}

#[test]
fn each_content_has_the_hint_services_read() {
    let hints = [
        Autofill::Username,
        Autofill::CurrentPassword,
        Autofill::NewPassword,
        Autofill::OneTimeCode,
    ]
    .map(hint);
    assert_eq!(hints, ["username", "password", "newPassword", "smsOTPCode"]);
}

#[test]
fn the_field_a_form_was_sent_from_waits_for_an_edit_or_for_the_user_to_leave_it() {
    let mut page = Page::new();
    let (name, password) = (page.id(NAME), page.id(PASSWORD));
    page.focus(Some(PASSWORD));
    page.show();
    // The edit that sends the form is told with it, and not again after it.
    page.type_into(PASSWORD, "123456");
    let sent = page.form.clone();
    assert_eq!(
        page.session.submit(&sent),
        [
            AutofillNotice::Changed(password, "123456".into()),
            AutofillNotice::Commit
        ]
    );
    assert_eq!(page.show(), []);

    // Read-only while the application signs in, its fields are not told.
    page.session.show(&[], 2.0);
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Shown(name, true),
            AutofillNotice::Shown(password, true)
        ]
    );

    page.focus(Some(NAME));
    assert_eq!(page.show(), [AutofillNotice::Entered(name)]);
    page.focus(Some(PASSWORD));
    assert_eq!(
        page.show(),
        [
            AutofillNotice::Exited(name),
            AutofillNotice::Entered(password)
        ]
    );
}

#[test]
fn a_commit_of_one_form_leaves_the_user_in_the_other() {
    let (mut first, second) = (Page::new(), Page::new());
    let mut forms = [first.form.clone(), second.form];
    let session = &mut first.session;
    session.show(&forms, 2.0);
    let [name, other] = [&forms[0], &forms[1]]
        .map(|form| i32::try_from(form.fields[NAME].id.get()).expect("a small id"));
    forms[0].fields[NAME].focused = true;
    session.show(&forms, 2.0);
    forms[0].fields[NAME].focused = false;
    forms[1].fields[NAME].focused = true;
    session.show(&forms, 2.0);
    let (sent, left) = (forms[0].clone(), forms[1].clone());
    assert_eq!(
        session.submit(&sent),
        [AutofillNotice::Commit, AutofillNotice::Entered(other)]
    );
    assert_eq!(session.show(&forms, 2.0), [], "it is entered once");
    assert_eq!(session.submit(&sent), []);
    assert_eq!(
        session.submit(&left),
        [AutofillNotice::Commit],
        "the other form is followed still"
    );

    // One that leaves ends the session of the one the user is in as well.
    forms[1].fields[NAME].focused = false;
    forms[0].fields[NAME].focused = true;
    assert_eq!(session.show(&forms, 2.0), [AutofillNotice::Entered(name)]);
    forms[0].fields[NAME].focused = false;
    forms[1].fields[NAME].focused = true;
    session.show(&forms, 2.0);
    let notices = session.show(&forms[1..], 2.0);
    assert!(notices.ends_with(&[AutofillNotice::Commit, AutofillNotice::Entered(other)]));
}

#[test]
fn a_view_that_missed_a_post_is_told_the_form_to_save_and_how_the_window_stands() {
    let mut page = Page::new();
    let (name, password) = (page.id(NAME), page.id(PASSWORD));
    page.focus(Some(PASSWORD));
    page.show();
    page.type_into(PASSWORD, "hunter2");
    let sent = page.form.clone();
    let missed = page.session.submit(&sent);
    page.type_into(PASSWORD, "");
    page.focus(Some(NAME));
    page.show();
    let stands = [
        AutofillNotice::Changed(name, String::new()),
        AutofillNotice::Shown(name, true),
        AutofillNotice::Changed(password, String::new()),
        AutofillNotice::Shown(password, true),
        AutofillNotice::Entered(name),
    ];
    let again = page.session.tell_again(missed.clone());
    assert_eq!(again, [missed, stands.to_vec()].concat());
    let moved = vec![
        AutofillNotice::Changed(name, "old".into()),
        AutofillNotice::Exited(password),
        AutofillNotice::Entered(name),
    ];
    let again = page.session.tell_again(moved);
    assert_eq!(again[0], AutofillNotice::Exited(password));
    assert_eq!(again[1..], stands);
}

#[test]
fn a_closed_window_saves_nothing_and_says_so_once() {
    let mut page = Page::new();
    assert_eq!(page.session.close(), [AutofillNotice::Cancel]);
    assert_eq!(page.session.close(), []);
}

#[test]
fn a_form_sent_while_its_focused_field_is_out_of_view_is_not_asked_about_as_it_comes_back() {
    let mut page = Page::new();
    let name = page.id(NAME);
    page.focus(Some(NAME));
    page.show();
    let shown = page.form.fields[NAME].shown.take();
    page.show();
    let sent = page.form.clone();
    assert_eq!(page.session.submit(&sent), [AutofillNotice::Commit]);
    page.form.fields[NAME].shown = shown;
    assert_eq!(page.show(), [AutofillNotice::Shown(name, true)]);
}

#[test]
fn only_an_edit_of_the_sent_field_or_leaving_it_has_it_entered_again() {
    let mut page = Page::new();
    let (name, password) = (page.id(NAME), page.id(PASSWORD));
    page.focus(Some(PASSWORD));
    page.show();
    let sent = page.form.clone();
    page.session.submit(&sent);
    page.type_into(NAME, "ada");
    assert_eq!(page.show(), [AutofillNotice::Changed(name, "ada".into())]);

    // The sent field alone is not told for a while, and comes back hidden.
    let mut without = page.form.clone();
    let field = without.fields.pop().expect("the password");
    assert_eq!(
        page.session.show(&[without], 2.0),
        [AutofillNotice::Shown(password, false)]
    );
    page.form.fields[PASSWORD].shown = None;
    assert_eq!(page.show(), []);
    page.form.fields[PASSWORD].shown = field.shown;
    assert_eq!(page.show(), [AutofillNotice::Shown(password, true)]);

    page.focus(None);
    page.show();
    page.focus(Some(PASSWORD));
    assert_eq!(page.show(), [AutofillNotice::Entered(password)]);
}

#[test]
fn a_commit_enters_no_field_of_another_form_that_is_out_of_view() {
    let (mut first, second) = (Page::new(), Page::new());
    let mut forms = [first.form.clone(), second.form];
    let session = &mut first.session;
    forms[0].fields[NAME].focused = true;
    session.show(&forms, 2.0);
    forms[0].fields[NAME].focused = false;
    forms[1].fields[NAME].focused = true;
    forms[1].fields[NAME].shown = None;
    session.show(&forms, 2.0);
    assert_eq!(session.submit(&forms[0]), [AutofillNotice::Commit]);
}
