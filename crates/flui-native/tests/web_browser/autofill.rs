//! The fields a password manager may fill, as the page holds them (ADR-0647):
//! real inputs of a real form over the canvas, whatever has the focus.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_foundation::geometry::{Bounds, Point, Size};
use flui_platform::text::autofill::{
    AutofillFieldId, AutofillFormId, AutofillHost, AutofillTarget, FillableField, FillableForm,
};
use flui_platform::text::store::{Autofill, TextInputOptions};
use flui_testing::text_store_kit::InMemoryTextStore;
use flui_testing::window_commands::AdmitAndApply as _;
use wasm_bindgen::prelude::*;
use wasm_bindgen_test::wasm_bindgen_test;

#[wasm_bindgen(inline_js = r#"
const input = name => document.querySelector(`flui-text-input form input[name="${name}"]`);
// What a password manager reads of the field: null where the page has none. `viewable` is what
// Bitwarden asks of a field before it fills one: a box, an opacity, and itself at its own centre.
export function fieldInput(name) {
    const field = input(name);
    if (!field) return 'null';
    const box = field.getBoundingClientRect();
    const canvas = document.getElementById('flui-canvas').getBoundingClientRect();
    const centre = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
    return JSON.stringify({
        kind: field.type,
        autocomplete: field.autocomplete,
        value: field.value,
        focused: document.activeElement === field,
        hidden: field.getAttribute('aria-hidden') === 'true',
        place: [box.left - canvas.left, box.top - canvas.top, box.width, box.height],
        viewable: centre === field && getComputedStyle(field).opacity === '1',
    });
}
export function formCount() { return document.querySelectorAll('flui-text-input form').length; }
export function oneForm(first, second) { return input(first).form === input(second).form; }
// A manager fills a field it may have focused: the value, then the events it sends.
export function fillInput(name, value) {
    const field = input(name);
    field.value = value;
    field.dispatchEvent(new Event('input', { bubbles: true }));
    field.dispatchEvent(new Event('change', { bubbles: true }));
}
export function focusInput(name) { input(name).focus(); }
// The focus event without a focus, as Chromium sends it around a text it fills on its own.
export function announceFocus(name) { input(name).dispatchEvent(new FocusEvent("focus")); }
// A press of the mouse in the middle of the field, and its release, as the browser delivers them:
// the canvas captured the pointer with the press. Whether the canvas's own listeners saw the press
// at the field's place, in the canvas.
export function pressInput(name) {
    const field = input(name);
    const box = field.getBoundingClientRect();
    const at = { clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 };
    const canvas = document.getElementById('flui-canvas');
    const seen = [];
    const heard = event => seen.push(event.offsetX, event.offsetY);
    canvas.addEventListener('pointerdown', heard);
    const pointer = { bubbles: true, cancelable: true, pointerId: 1, pointerType: 'mouse', isPrimary: true };
    field.dispatchEvent(new PointerEvent('pointerdown', { ...pointer, ...at, button: 0, buttons: 1 }));
    const down = new MouseEvent('mousedown', { bubbles: true, cancelable: true, ...at, button: 0 });
    field.dispatchEvent(down);
    canvas.dispatchEvent(new PointerEvent('pointerup', { ...pointer, ...at, button: 0, buttons: 0 }));
    canvas.removeEventListener('pointerdown', heard);
    return seen;
}
// The pointer crosses from the canvas onto the field: what the canvas heard leave.
export function crossOnto(name) {
    const canvas = document.getElementById('flui-canvas');
    let left = 0;
    const heard = () => { left += 1; };
    canvas.addEventListener('pointerleave', heard);
    canvas.dispatchEvent(new PointerEvent('pointerleave', { pointerType: 'mouse', relatedTarget: input(name) }));
    input(name).dispatchEvent(new PointerEvent('pointerenter', { pointerType: 'mouse', relatedTarget: canvas }));
    canvas.removeEventListener('pointerleave', heard);
    return left;
}
const centre = field => {
    const box = field.getBoundingClientRect();
    return { clientX: box.left + box.width / 2, clientY: box.top + box.height / 2 };
};
// Where in the canvas its listeners saw a wheel that turned over the field.
export function wheelOver(name) {
    const canvas = document.getElementById('flui-canvas');
    const seen = [];
    const heard = event => seen.push(event.offsetX, event.offsetY);
    canvas.addEventListener('wheel', heard);
    input(name).dispatchEvent(new WheelEvent('wheel', { bubbles: true, cancelable: true, deltaY: 10, ...centre(input(name)) }));
    canvas.removeEventListener('wheel', heard);
    return seen;
}
// What the canvas heard of a drag that came onto it, went over the field and left the page there.
export function dragAcross(name) {
    const canvas = document.getElementById('flui-canvas');
    const field = input(name);
    const seen = [];
    const heard = event => seen.push(event.type);
    const kinds = ['dragenter', 'dragover', 'dragleave'];
    for (const kind of kinds) canvas.addEventListener(kind, heard);
    const send = (target, kind, relatedTarget) => target.dispatchEvent(
        new DragEvent(kind, { bubbles: true, cancelable: true, relatedTarget, dataTransfer: new DataTransfer() }));
    send(canvas, 'dragenter', document.body);
    send(field, 'dragenter', canvas);
    send(canvas, 'dragleave', field);
    send(field, 'dragover', null);
    send(field, 'dragleave', null);
    for (const kind of kinds) canvas.removeEventListener(kind, heard);
    return seen;
}
export function moveCanvas(style) { document.getElementById('flui-canvas').style.cssText = style; }
export function transformBody(transform) { document.body.style.transform = transform; }
export function resizePage() { window.dispatchEvent(new Event('resize')); }
// From now on, what each form that is submitted holds, as [name, value] pairs.
let submitted = [];
const onSubmit = event => {
    submitted.push([...event.target.elements].map(field => [field.name, field.value]));
};
export function watchSubmits() {
    submitted = [];
    document.addEventListener('submit', onSubmit, true);
}
export function takeSubmits() { return JSON.stringify(submitted.splice(0)); }
// A key event that names no key, as a manager sends them around a fill, at the focus.
export function namelessKey() { document.activeElement.dispatchEvent(new KeyboardEvent('keydown', { bubbles: true })); }
"#)]
extern "C" {
    #[wasm_bindgen(js_name = fieldInput)]
    fn field_input(name: &str) -> String;
    #[wasm_bindgen(js_name = formCount)]
    fn form_count() -> u32;
    #[wasm_bindgen(js_name = oneForm)]
    fn one_form(first: &str, second: &str) -> bool;
    #[wasm_bindgen(js_name = fillInput)]
    fn fill_input(name: &str, value: &str);
    #[wasm_bindgen(js_name = focusInput)]
    fn focus_input(name: &str);
    #[wasm_bindgen(js_name = announceFocus)]
    fn announce_focus(name: &str);
    #[wasm_bindgen(js_name = pressInput)]
    fn press_input(name: &str) -> Vec<f64>;
    #[wasm_bindgen(js_name = crossOnto)]
    fn cross_onto(name: &str) -> u32;
    #[wasm_bindgen(js_name = wheelOver)]
    fn wheel_over(name: &str) -> Vec<f64>;
    #[wasm_bindgen(js_name = dragAcross)]
    fn drag_across(name: &str) -> Vec<String>;
    #[wasm_bindgen(js_name = moveCanvas)]
    fn move_canvas(style: &str);
    #[wasm_bindgen(js_name = transformBody)]
    fn transform_body(transform: &str);
    #[wasm_bindgen(js_name = resizePage)]
    fn resize_page();
    #[wasm_bindgen(js_name = watchSubmits)]
    fn watch_submits();
    #[wasm_bindgen(js_name = takeSubmits)]
    fn take_submits() -> String;
    #[wasm_bindgen(js_name = namelessKey)]
    fn nameless_key();
}

const NAME: &str = "username";
const PASSWORD: &str = "current-password";

#[derive(Debug, serde::Deserialize)]
struct Input {
    kind: String,
    autocomplete: String,
    value: String,
    focused: bool,
    hidden: bool,
    place: [f64; 4],
    viewable: bool,
}

fn input(name: &str) -> Input {
    serde_json::from_str::<Option<Input>>(&field_input(name))
        .expect("the page's answer")
        .unwrap_or_else(|| panic!("the page has no input named {name}"))
}

/// One field of the page, and what it holds.
struct Field {
    id: AutofillFieldId,
    content: Cell<Autofill>,
    top: f64,
    /// The window shows it.
    shown: Cell<bool>,
    text: RefCell<String>,
    store: Rc<InMemoryTextStore>,
}

/// A window's sign-in form, as its widgets tell the host of it.
struct SignIn {
    form: Cell<AutofillFormId>,
    fields: [Field; 2],
    focused: Cell<Option<AutofillFieldId>>,
    /// What lies over the fields, which takes their presses.
    covered: Cell<bool>,
    /// What the host asked, in order.
    asked: RefCell<Vec<String>>,
}

impl SignIn {
    fn new() -> Rc<Self> {
        let field = |content, top| {
            let store = InMemoryTextStore::new("");
            store.set_text_input(TextInputOptions::TEXT.autofill(content));
            Field {
                id: AutofillFieldId::mint(),
                content: Cell::new(content),
                top,
                shown: Cell::new(true),
                text: RefCell::default(),
                store,
            }
        };
        Rc::new(Self {
            form: Cell::new(AutofillFormId::mint()),
            fields: [
                field(Autofill::Username, 20.0),
                field(Autofill::CurrentPassword, 60.0),
            ],
            focused: Cell::new(None),
            covered: Cell::new(false),
            asked: RefCell::default(),
        })
    }

    fn forms(&self) -> Vec<FillableForm> {
        let fields = (self.fields.iter())
            .map(|field| FillableField {
                id: field.id,
                content: field.content.get(),
                protected: field.content.get() == Autofill::CurrentPassword,
                focused: self.focused.get() == Some(field.id),
                shown: (field.shown.get())
                    .then(|| Bounds::new(Point::new(20.0, field.top), Size::new(200.0, 30.0))),
                text: field.text.borrow().clone(),
            })
            .collect();
        vec![FillableForm {
            id: self.form.get(),
            fields,
        }]
    }

    fn field(&self, id: AutofillFieldId) -> &Field {
        (self.fields.iter())
            .find(|field| field.id == id)
            .expect("a field of the form")
    }

    fn take_asked(&self) -> Vec<String> {
        self.asked.take()
    }
}

impl AutofillTarget for SignIn {
    fn fill(&self, field: AutofillFieldId, text: &str) {
        let field = self.field(field);
        (self.asked.borrow_mut()).push(format!("fill {:?} {text}", field.content.get()));
        text.clone_into(&mut field.text.borrow_mut());
    }

    fn focus(&self, field: AutofillFieldId) -> bool {
        (self.asked.borrow_mut()).push(format!("focus {:?}", self.field(field).content.get()));
        !self.covered.get()
    }

    fn text(&self, field: AutofillFieldId) -> Option<String> {
        Some(self.field(field).text.borrow().clone())
    }

    fn takes_press(&self, field: AutofillFieldId, point: Point<f64>) -> bool {
        let field = self.field(field);
        let inside =
            (20.0..220.0).contains(&point.x) && (field.top..field.top + 30.0).contains(&point.y);
        inside && !self.covered.get()
    }
}

/// A window that shows the form.
struct Page {
    canvas: super::HostedCanvas,
    autofill: Rc<dyn AutofillHost>,
    form: Rc<SignIn>,
}

impl Page {
    fn open() -> Self {
        let canvas = super::HostedCanvas::open();
        let autofill = canvas.host.autofill().expect("a browser fills fields");
        let form = SignIn::new();
        let target = Rc::downgrade(&form);
        autofill.set_target(Some(target));
        let page = Self {
            canvas,
            autofill,
            form,
        };
        page.show();
        page
    }

    fn show(&self) {
        self.autofill.show_forms(&self.form.forms());
    }

    /// The window moves its focus to `content`, as its field does: the store
    /// is served, then the fields are told.
    fn focus(&self, content: Autofill) {
        let field = (self.form.fields.iter())
            .find(|field| field.content.get() == content)
            .expect("a field");
        self.form.focused.set(Some(field.id));
        let store = super::as_store(&field.store);
        self.canvas.host.focus_store(Some(store));
        self.show();
    }

    fn close(self) {
        self.canvas.window.close_now();
    }
}

#[wasm_bindgen_test]
fn a_password_manager_finds_both_fields_where_they_are_drawn() {
    let page = Page::open();
    let (name, password) = (input(NAME), input(PASSWORD));
    assert_eq!(
        (name.kind.as_str(), password.kind.as_str()),
        ("text", "password")
    );
    assert_eq!(name.autocomplete, NAME);
    assert_eq!(password.autocomplete, PASSWORD);
    assert_eq!(name.place, [20.0, 20.0, 200.0, 30.0]);
    assert_eq!(password.place, [20.0, 60.0, 200.0, 30.0]);
    assert!(name.viewable && password.viewable, "{name:?} {password:?}");
    assert!(!name.hidden && !name.focused && !password.focused);
    assert!(one_form(NAME, PASSWORD));
    page.close();
    assert_eq!(form_count(), 0, "a closed window leaves no form");
}

#[wasm_bindgen_test]
fn what_a_manager_writes_is_an_edit_of_each_field() {
    let page = Page::open();
    fill_input(NAME, "ada");
    fill_input(PASSWORD, "hunter2");
    assert_eq!(
        page.form.take_asked(),
        ["fill Username ada", "fill CurrentPassword hunter2"],
        "once each, whichever of the two events came first"
    );
    page.show();
    assert_eq!(input(PASSWORD).value, "hunter2");
    // The application clears a field: its input follows.
    page.form.fields[1].text.take();
    page.show();
    assert_eq!(input(PASSWORD).value, "");
    page.close();
}

#[wasm_bindgen_test]
fn an_input_is_left_alone_while_its_field_did_not_change() {
    let page = Page::open();
    // The browser put a saved text in and tells no one before the user
    // touches the page.
    js_sys::eval("document.querySelector('flui-text-input input').value = 'saved'")
        .expect("the page runs it");
    page.form.fields[1].text.replace("typed".to_owned());
    page.show();
    assert_eq!(input(NAME).value, "saved");
    page.close();
}

#[wasm_bindgen_test]
fn a_press_on_a_field_reaches_the_canvas_and_focuses_its_input() {
    let page = Page::open();
    assert_eq!(
        press_input(PASSWORD),
        [120.0, 75.0],
        "the place in the canvas"
    );
    assert!(input(PASSWORD).focused);
    assert_eq!(page.form.take_asked(), ["focus CurrentPassword"]);

    // What is drawn over the field took the press.
    page.form.covered.set(true);
    press_input(NAME);
    assert!(!input(NAME).focused && !input(PASSWORD).focused);
    assert_eq!(super::page_focus(), "canvas");
    page.close();
}

#[wasm_bindgen_test]
fn the_pointer_crossing_onto_a_field_does_not_leave_the_canvas() {
    let page = Page::open();
    assert_eq!(cross_onto(NAME), 0);
    page.close();
}

#[wasm_bindgen_test]
async fn the_focused_field_is_edited_through_its_input() {
    let page = Page::open();
    super::focus_canvas();
    page.form.fields[1].text.replace("ab".to_owned());
    let store = &page.form.fields[1].store;
    store.app_replace(
        flui_platform::text::store::utf16::Utf16Range::try_new(
            flui_platform::text::store::utf16::Utf16Offset::ZERO,
            flui_platform::text::store::utf16::Utf16Offset::ZERO,
        )
        .expect("a range"),
        "ab",
    );
    page.focus(Autofill::CurrentPassword);
    super::wait(0).await;
    let password = input(PASSWORD);
    assert!(password.focused, "the input method edits it: {password:?}");
    assert_eq!(password.value, "ab");

    fill_input(PASSWORD, "abc");
    assert_eq!(store.text(), "abc", "an edit of the served store");
    assert_eq!(
        page.form.take_asked(),
        Vec::<String>::new(),
        "and nothing beside it"
    );
    let keys = page.canvas.keys.borrow().len();
    super::key_at_focus("Enter", None);
    nameless_key();
    assert_eq!(
        page.canvas.keys.borrow().len(),
        keys + 1,
        "one key, one event"
    );

    // The focus goes on to the field before it, and then to no field.
    page.focus(Autofill::Username);
    super::wait(0).await;
    assert!(input(NAME).focused);
    assert_eq!(input(PASSWORD).autocomplete, PASSWORD, "it keeps its hints");
    page.form.focused.set(None);
    page.canvas.host.focus_store(None);
    page.show();
    assert_eq!(super::page_focus(), "canvas");
    page.close();
}

#[wasm_bindgen_test]
fn an_input_a_manager_focuses_gives_its_field_the_focus() {
    let page = Page::open();
    announce_focus(PASSWORD);
    assert_eq!(
        page.form.take_asked(),
        Vec::<String>::new(),
        "no focus moved"
    );
    focus_input(PASSWORD);
    assert_eq!(page.form.take_asked(), ["focus CurrentPassword"]);
    assert!(input(PASSWORD).focused);
    page.form.covered.set(true);
    focus_input(NAME);
    assert_eq!(super::page_focus(), "canvas", "a field that refuses it");
    page.close();
}

#[wasm_bindgen_test]
fn a_form_the_user_is_done_with_submits_what_the_user_gave_it() {
    let page = Page::open();
    watch_submits();
    fill_input(NAME, "ada");
    fill_input(PASSWORD, "hunter2");
    page.show();
    let sent = page.form.forms();
    // The press that sent it cleared the password in the same event.
    page.form.fields[1].text.take();
    page.autofill.submit_form(&sent[0]);
    page.show();
    let login = r#"[[["username","ada"],["current-password","hunter2"]]]"#;
    assert_eq!(take_submits(), login);
    assert_eq!(input(PASSWORD).value, "", "the field is as it was made");
    page.autofill.show_forms(&[]);
    assert_eq!(take_submits(), "[]", "it was offered already");
    assert_eq!(form_count(), 0);

    // A form that goes away with text nobody was offered to keep.
    page.form.form.set(AutofillFormId::mint());
    page.form.fields[0].text.take();
    page.show();
    assert_eq!(take_submits(), "[]");
    fill_input(NAME, "bob");
    page.show();
    page.autofill.show_forms(&[]);
    assert!(take_submits().contains("bob"));

    // What the application put in is nothing to save.
    page.show();
    page.form.fields[0].text.replace("carol".to_owned());
    page.show();
    page.autofill.show_forms(&[]);
    assert_eq!(take_submits(), "[]", "the user gave it nothing");

    // A window that closes saves nothing.
    page.show();
    fill_input(NAME, "dave");
    page.close();
    assert_eq!(take_submits(), "[]");
}

#[wasm_bindgen_test]
fn what_the_user_types_into_the_focused_field_is_saved_as_it_leaves() {
    let page = Page::open();
    watch_submits();
    super::focus_canvas();
    page.focus(Autofill::Username);
    fill_input(NAME, "ada");
    page.form.fields[0].text.replace("ada".to_owned());
    page.form.focused.set(None);
    page.canvas.host.focus_store(None);
    page.show();
    page.autofill.show_forms(&[]);
    assert!(take_submits().contains("ada"));
    page.close();
}

#[wasm_bindgen_test]
fn a_field_that_asks_for_another_content_says_so() {
    let page = Page::open();
    page.form.fields[1].content.set(Autofill::NewPassword);
    page.show();
    let password = input("new-password");
    assert_eq!(password.autocomplete, "new-password");
    assert_eq!(field_input(PASSWORD), "null");
    page.close();
}

#[wasm_bindgen_test]
async fn the_fields_go_where_the_page_puts_the_canvas_and_hide_with_it() {
    let page = Page::open();
    // `fieldInput` reads a place from the canvas's own box, so each is the
    // place the field was drawn at, in the page's scale.
    move_canvas("position:absolute;left:30px;top:50px");
    page.form.fields[0].text.replace("a".to_owned());
    page.show();
    assert_eq!(input(NAME).place, [20.0, 20.0, 200.0, 30.0]);

    // Without a word to the window: the next pointer over the old place.
    move_canvas("position:absolute;left:60px;top:90px");
    cross_onto(NAME);
    assert_eq!(input(NAME).place, [20.0, 20.0, 200.0, 30.0]);

    transform_body("scale(0.5)");
    resize_page();
    assert_eq!(input(NAME).place, [10.0, 10.0, 100.0, 15.0]);
    assert!(input(NAME).viewable);
    transform_body("");

    move_canvas("display:none");
    super::wait(0).await;
    assert_eq!(input(NAME).place[2..], [0.0, 0.0], "it has no box to press");
    move_canvas("");
    super::wait(50).await;
    assert!(input(NAME).viewable);
    page.close();
}

#[wasm_bindgen_test]
async fn a_focused_field_no_longer_offered_keeps_the_keyboard_in_the_window() {
    let page = Page::open();
    super::focus_canvas();
    page.focus(Autofill::Username);
    super::wait(0).await;
    assert!(input(NAME).focused);
    // The field keeps the focus, and names nothing to be filled with.
    let mut forms = page.form.forms();
    forms[0].fields.remove(0);
    page.autofill.show_forms(&forms);
    super::wait(0).await;
    assert!(
        page.canvas.window.state().focus.is_focused(),
        "the keyboard is the window's"
    );
    assert_ne!(super::page_focus(), "body");
    page.close();
}

#[wasm_bindgen_test]
async fn an_edit_the_field_did_not_take_leaves_its_input() {
    let page = Page::open();
    super::focus_canvas();
    page.form.fields[0].text.replace("ab".to_owned());
    page.focus(Autofill::Username);
    super::wait(0).await;
    fill_input(NAME, "abc");
    // The field holds what it held as its store is served anew.
    page.canvas.host.focus_store(None);
    page.focus(Autofill::Username);
    super::wait(0).await;
    assert_eq!(input(NAME).value, "ab");
    page.close();
}

#[wasm_bindgen_test]
fn the_fields_are_in_front_of_a_canvas_the_page_put_higher_with_its_cursor() {
    let page = Page::open();
    move_canvas("position:relative;z-index:3;cursor:help");
    resize_page();
    assert!(input(NAME).viewable);
    let cursor = js_sys::eval(
        "getComputedStyle(document.querySelector('flui-text-input form input')).cursor",
    );
    assert_eq!(
        cursor.expect("the page runs it").as_string().as_deref(),
        Some("help")
    );
    page.close();
}

#[wasm_bindgen_test]
fn a_form_sent_with_a_screen_reader_on_is_offered_once() {
    let page = Page::open();
    page.focus(Autofill::CurrentPassword);
    super::accessibility::activate_placeholder();
    watch_submits();
    for (field, text) in page.form.fields.iter().zip(["ada", "hunter2"]) {
        field.text.replace(text.to_owned());
    }
    page.show();
    page.autofill.submit_form(&page.form.forms()[0]);
    page.form.fields[1].text.take();
    page.show();
    assert!(take_submits().contains("hunter2"));
    page.autofill.show_forms(&[]);
    assert_eq!(take_submits(), "[]");
    page.close();
}
#[wasm_bindgen_test]
async fn a_focus_that_comes_back_at_once_is_served_through_its_input_again() {
    let page = Page::open();
    super::focus_canvas();
    page.focus(Autofill::Username);
    super::wait(0).await;
    page.canvas.host.focus_store(None);
    page.focus(Autofill::Username);
    super::wait(0).await;
    fill_input(NAME, "a");
    assert_eq!(page.form.fields[0].store.text(), "a");
    assert_eq!(page.form.take_asked(), Vec::<String>::new());
    page.close();
}

#[wasm_bindgen_test]
fn a_late_focus_leaves_a_saved_text_the_browser_shows() {
    let page = Page::open();
    super::focus_canvas();
    js_sys::eval("document.querySelector('flui-text-input form input').value = 'saved'")
        .expect("the page runs it");
    page.focus(Autofill::Username);
    assert_eq!(input(NAME).value, "saved");
    page.close();
}

#[wasm_bindgen_test]
fn a_field_scrolled_away_is_out_of_reach_and_keeps_the_focus() {
    let page = Page::open();
    super::focus_canvas();
    page.focus(Autofill::Username);
    for field in &page.form.fields {
        field.shown.set(false);
    }
    page.show();
    let (name, password) = (input(NAME), input(PASSWORD));
    assert!(name.focused && !name.viewable, "{name:?}");
    assert_eq!(password.place[2..], [0.0, 0.0], "{password:?}");
    page.close();
}

#[wasm_bindgen_test]
fn a_wheel_and_a_drag_over_a_field_are_the_canvass() {
    let page = Page::open();
    assert_eq!(wheel_over(PASSWORD), [120.0, 75.0]);
    assert_eq!(
        drag_across(NAME),
        ["dragenter", "dragover", "dragleave"],
        "onto the canvas, over the field and out of both"
    );
    page.close();
}

#[wasm_bindgen_test]
fn a_screen_reader_reads_the_fields_of_the_tree_alone() {
    let page = Page::open();
    page.focus(Autofill::Username);
    let accessibility = page.canvas.window.accessibility().expect("the web has it");
    super::accessibility::activate_placeholder();
    drop(accessibility);
    let name = input(NAME);
    assert!(name.hidden && !name.focused);
    fill_input(PASSWORD, "hunter2");
    assert_eq!(page.form.take_asked(), ["fill CurrentPassword hunter2"]);
    page.close();
}
