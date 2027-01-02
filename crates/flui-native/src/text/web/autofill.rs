//! The page's side of autofill (ADR-0647): a real `<form>` with one real
//! `<input>` for each field of the window that the browser, or a password
//! manager in it, may fill.
//!
//! A password manager reads the page's elements, and a canvas has none. So
//! every field the window says may be filled has an input over the place it
//! is drawn at, whether or not it has the focus: transparent, as the canvas
//! draws the field, and otherwise as a page's own. A manager that looks for
//! what the user sees passes over an input with no opacity, no size, or with
//! something else at its centre, so these have all three.
//!
//! - **Pointer.** The input lies over the canvas, so the pointer reaches it
//!   first: each of its events is sent to the canvas again, where the press
//!   captures the pointer, and the canvas hears nothing of the pointer
//!   or a drag crossing between the two.
//! - **Focus.** A press that lands on the field focuses its input, in the
//!   press's own handler, so a phone opens its keyboard and the browser its
//!   list of accounts. An input a manager focuses gives its field the focus.
//!   The focused field's store is served through its input
//!   ([`FocusedField::name_filled`]).
//! - **Text.** An input holds what its field holds, a password in clear as a
//!   page's own does. What a manager writes into one is an edit of the field.
//! - **Saving.** A form that was sent, or that left the window with text the
//!   user gave it and the browser was not offered, submits: the browser sees the login and offers to keep it.
//!   The submission goes nowhere.
//!
//! While the semantics host mirrors the tree, the focused field is edited
//! through the host's element, and these inputs are hidden from a screen
//! reader, which would read each field twice.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use flui_foundation::geometry::{Bounds, Point};
use flui_platform::input::keyboard::{KeyPress, KeyState};
use flui_platform::text::autofill::{
    AutofillFieldId, AutofillFormId, AutofillHost, AutofillTarget, FillableField, FillableForm,
};
use flui_platform::text::store::Autofill;
use wasm_bindgen::{JsCast as _, prelude::*};

use super::ime::autofill_token;
use super::input::focus_unscrolled;
use crate::owner::web::event::pointer_position;
use crate::owner::web::listener::{
    CanvasListener, HeardOnCanvas, viewport_listeners, warn_failure,
};
use crate::owner::web::overlay::{self, StyleObserver, pixels};
use crate::owner::web::{
    Accepting, CanvasEditor, CanvasKeys, CanvasRef, EDITOR_FONT_SIZE, FocusedField,
};

#[wasm_bindgen(inline_js = "
const relayed = [
    'pointerdown', 'pointermove', 'pointerrawupdate', 'pointerup', 'pointercancel',
    'pointerenter', 'pointerleave', 'wheel', 'contextmenu',
    'dragenter', 'dragover', 'dragleave', 'drop',
];
const crossings = ['pointerenter', 'pointerleave', 'dragenter', 'dragleave'];
// Whether `node` is `canvas`, or the pane that takes the pointer in its place while the window
// holds native views.
const isCanvas = (node, canvas) => node === canvas
    || (node?.localName === 'flui-pointer' && node.parentNode === canvas.parentNode);
// The pointer goes between the canvas and a field over it: nobody is told. A drag that is let
// onto one is let onto the other, and its next `dragover` is asked.
const cross = event => {
    event.stopImmediatePropagation();
    if (event.type === 'dragenter') event.preventDefault();
};
// Send each pointer event on `input`, which lies in `host` over `canvas`, to the
// canvas again, and answer the browser as the canvas did.
export function relayPointer(input, canvas, host) {
    const relay = event => {
        const other = event.relatedTarget;
        if (crossings.includes(event.type) && (isCanvas(other, canvas) || host.contains(other))) {
            return cross(event);
        }
        event.stopPropagation();
        const copy = new event.constructor(event.type, event);
        const [left, top] = input.fluiPlace ?? [0, 0];
        Object.defineProperties(copy, {
            offsetX: { value: event.offsetX + left },
            offsetY: { value: event.offsetY + top },
            timeStamp: { value: event.timeStamp },
        });
        if (!canvas.dispatchEvent(copy)) event.preventDefault();
    };
    for (const kind of relayed) input.addEventListener(kind, relay, { passive: false });
}
// Where in the canvas `input` lies.
export function setPlace(input, left, top) { input.fluiPlace = [left, top]; }
// What the browser paints on a field it filled and on selected text, which the
// style attribute cannot reach. The answer takes it away.
const painted = `
flui-text-input form input::selection { color: transparent; background: transparent; }
flui-text-input form input::-ms-reveal { display: none; }
${[':autofill', ':-webkit-autofill'].map(filled => `
flui-text-input form input${filled} {
    -webkit-text-fill-color: transparent !important;
    -webkit-background-clip: text !important;
    background-clip: text !important;
    box-shadow: none !important;
    filter: none !important;
    transition: background-color 0s 999999s, color 0s 999999s !important;
}`).join('')}`;
// Make the inputs in `host` one with `canvas`: crossing between them is no
// leaving of the canvas. The answer undoes it.
export function joinCanvas(canvas, host) {
    // In the capture phase from above, before the canvas and the pane hear it.
    const root = canvas.getRootNode();
    const crossing = event => {
        if (isCanvas(event.target, canvas) && host.contains(event.relatedTarget)) cross(event);
    };
    for (const kind of crossings) root.addEventListener(kind, crossing, true);
    let sheet = null;
    if (root.adoptedStyleSheets) {
        sheet = new CSSStyleSheet();
        sheet.replaceSync(painted);
        root.adoptedStyleSheets = [...root.adoptedStyleSheets, sheet];
    }
    return () => {
        for (const kind of crossings) root.removeEventListener(kind, crossing, true);
        if (sheet) root.adoptedStyleSheets = root.adoptedStyleSheets.filter(it => it !== sheet);
    };
}
")]
extern "C" {
    #[wasm_bindgen(js_name = relayPointer)]
    fn relay_pointer(
        input: &web_sys::HtmlInputElement,
        canvas: &web_sys::HtmlCanvasElement,
        host: &web_sys::HtmlElement,
    );
    #[wasm_bindgen(js_name = setPlace)]
    fn set_place(input: &web_sys::HtmlInputElement, left: f64, top: f64);
    #[wasm_bindgen(catch, js_name = joinCanvas)]
    fn join_canvas(
        canvas: &web_sys::HtmlCanvasElement,
        host: &web_sys::HtmlElement,
    ) -> Result<js_sys::Function, JsValue>;
}

/// The input a field is filled through.
struct FieldInput {
    id: AutofillFieldId,
    element: web_sys::HtmlInputElement,
    /// What it may be filled with.
    content: Cell<Autofill>,
    /// Where the field was drawn last, in the canvas.
    place: Cell<Bounds<f64>>,
    /// What the field held when it was last told, or what was written into
    /// the input since.
    text: RefCell<String>,
    listeners: RefCell<Vec<CanvasListener>>,
}

/// A form of the window in the page.
struct PageForm {
    id: AutofillFormId,
    element: web_sys::HtmlFormElement,
    fields: Vec<Rc<FieldInput>>,
    /// It holds text the user gave it that the browser was not offered to keep
    /// yet.
    unsaved: bool,
    _submit: CanvasListener,
}

impl PageForm {
    /// Submit to the page, which the browser offers to save the login for.
    fn submit(&mut self) {
        self.unsaved = false;
        if let Err(error) = self.element.request_submit() {
            warn_failure("a sent form did not reach the browser", &error);
        }
    }

    /// The form left the window: what it holds and was not offered yet is.
    fn leave(mut self) {
        let holds_text = (self.fields.iter()).any(|field| !field.element.value().is_empty());
        if self.unsaved && holds_text {
            self.submit();
        }
        self.element.remove();
    }
}

/// The autofill of one canvas window; see the module doc.
pub(super) struct WebAutofill {
    canvas: web_sys::HtmlCanvasElement,
    /// The text-input host, which the forms stand in.
    host: web_sys::HtmlElement,
    accepting: Accepting,
    heard: Rc<HeardOnCanvas>,
    keys: Rc<dyn CanvasKeys>,
    editor: Rc<dyn CanvasEditor>,
    field: Rc<FocusedField>,
    target: RefCell<Option<Weak<dyn AutofillTarget>>>,
    /// The forms in the page. Taken out while the page is changed: a change
    /// of focus runs listeners.
    forms: RefCell<Vec<PageForm>>,
    /// The field the window's input method edits, as told last.
    focused: Cell<Option<AutofillFieldId>>,
    /// What keeps the inputs over the canvas; there while the page has any.
    joined: RefCell<Option<Joined>>,
    this: Weak<Self>,
}

/// What the page holds while the window has fields the browser may fill.
struct Joined {
    /// The element the forms stand in, over the canvas.
    layer: web_sys::HtmlElement,
    leave_canvas: js_sys::Function,
    _viewport: Vec<CanvasListener>,
    _style: StyleObserver,
}

impl Drop for Joined {
    fn drop(&mut self) {
        if let Err(error) = self.leave_canvas.call0(&JsValue::NULL) {
            warn_failure("the canvas kept a listener of its fields", &error);
        }
        self.layer.remove();
    }
}

impl WebAutofill {
    pub(super) fn new(window: &CanvasRef) -> Rc<Self> {
        let autofill = Rc::new_cyclic(|this| Self {
            canvas: window.canvas.clone(),
            host: window.slots.text_input.clone(),
            accepting: window.accepting.clone(),
            heard: Rc::clone(&window.heard),
            keys: Rc::clone(&window.keys),
            editor: Rc::clone(&window.editor),
            field: Rc::clone(&window.field),
            target: RefCell::default(),
            forms: RefCell::default(),
            focused: Cell::new(None),
            joined: RefCell::default(),
            this: this.clone(),
        });
        let this = Rc::downgrade(&autofill);
        autofill.field.on_mirroring(Some(Rc::new(move || {
            if let Some(this) = this.upgrade() {
                this.mirroring_changed();
            }
        })));
        autofill
    }

    /// The window closed, or its content is gone: nothing is saved.
    pub(super) fn retire(&self) {
        *self.target.borrow_mut() = None;
        self.focused.set(None);
        self.field.name_filled(None);
        let forms = self.forms.take();
        self.let_go(forms.iter().flat_map(|form| &form.fields));
        for form in forms {
            form.element.remove();
        }
        drop(self.joined.borrow_mut().take());
    }

    /// Whether `element` is the input of a field.
    pub(super) fn is_field(&self, element: &web_sys::HtmlElement) -> bool {
        self.find(element).is_some()
    }

    /// What the field behind `element` holds: its store reads a protected
    /// text as bullets, one for each code unit.
    pub(super) fn text_of(&self, element: &web_sys::HtmlElement) -> Option<String> {
        let field = self.find(element)?;
        self.target()?.text(field.id)
    }

    /// Whether `element` holds `text`, or nobody wrote into it since: the browser
    /// may show another text in it, a saved one it lets nobody read yet.
    pub(super) fn was_given(&self, element: &web_sys::HtmlElement, text: &str) -> bool {
        (self.find(element)).is_some_and(|field| *field.text.borrow() == text)
    }

    /// The semantics host came or went: it reads the fields out in place of
    /// these inputs, and edits the focused one.
    fn mirroring_changed(&self) {
        for field in self.fields() {
            self.hide_from_readers(&field.element);
        }
        self.follow_focus();
    }

    fn fields(&self) -> Vec<Rc<FieldInput>> {
        (self.forms.borrow().iter())
            .flat_map(|form| form.fields.iter().cloned())
            .collect()
    }

    fn target(&self) -> Option<Rc<dyn AutofillTarget>> {
        self.target.borrow().as_ref()?.upgrade()
    }

    fn find(&self, element: &web_sys::HtmlElement) -> Option<Rc<FieldInput>> {
        (self.forms.borrow().iter())
            .flat_map(|form| &form.fields)
            .find(|field| field.element.is_same_node(Some(element.as_ref())))
            .cloned()
    }

    fn put_back(&self, forms: Vec<PageForm>) {
        *self.forms.borrow_mut() = forms;
    }

    fn has_page_focus(&self, element: &web_sys::Node) -> bool {
        (self.canvas.owner_document())
            .and_then(|document| document.active_element())
            .is_some_and(|active| active.is_same_node(Some(element)))
    }

    /// Let go of `gone`, inputs that leave the page: the text input is told to
    /// move the store one of them serves to the window's own editor, and the
    /// canvas gets the page's focus one of them has, which it hands on there.
    fn let_go<'a>(&self, gone: impl Iterator<Item = &'a Rc<FieldInput>>) {
        for field in gone {
            if self.field.serves(&field.element) {
                self.field.name_filled(None);
            }
            if self.has_page_focus(&field.element) {
                focus_unscrolled(&self.canvas);
            }
        }
    }

    /// The page's focus follows the window's, among the canvas and the
    /// inputs: the focused field is edited through its input. Called with the
    /// forms in place, which the text input asks about as it moves the store.
    fn follow_focus(&self) {
        let fields = self.fields();
        let focused = (self.focused.get())
            .filter(|_| !self.field.is_mirrored())
            .and_then(|id| fields.iter().find(|field| field.id == id));
        self.field
            .name_filled(focused.map(|field| field.element.as_ref()));
        let held = (fields.iter()).find(|field| self.has_page_focus(&field.element));
        match (focused, held) {
            (None, Some(_)) => focus_unscrolled(&self.canvas),
            (Some(focused), Some(held)) if held.id != focused.id => {
                focus_unscrolled(&focused.element);
            }
            (Some(focused), None) if self.has_page_focus(&self.canvas) => {
                focus_unscrolled(&focused.element);
            }
            _ => {}
        }
    }

    fn hide_from_readers(&self, element: &web_sys::HtmlInputElement) {
        let changed = if self.field.is_mirrored() {
            element.set_attribute("aria-hidden", "true")
        } else {
            element.remove_attribute("aria-hidden")
        };
        if let Err(error) = changed {
            warn_failure("a field's input kept an attribute", &error);
        }
    }

    /// Put the layer of the inputs over the canvas as the page shows it now:
    /// hidden with it, as high and with its cursor.
    fn stand(&self) {
        let joined = self.joined.borrow();
        let Some(Joined { layer, .. }) = &*joined else {
            return;
        };
        let hidden = overlay::is_hidden(&self.canvas);
        let style = layer.style();
        let computed = web_sys::window()
            .and_then(|window| window.get_computed_style(&self.canvas).ok().flatten());
        let of_canvas = |property| {
            (computed.as_ref())
                .and_then(|computed| computed.get_property_value(property).ok())
                .unwrap_or_default()
        };
        let stood = (style.set_property("display", if hidden { "none" } else { "block" }))
            .and_then(|()| style.set_property("cursor", &of_canvas("cursor")))
            // The pointer reaches it in front of a canvas the page put higher.
            .and_then(|()| style.set_property("z-index", &of_canvas("z-index")))
            .and_then(|()| {
                if hidden {
                    return Ok(());
                }
                overlay::stand_over(&self.canvas, layer)
            });
        if let Err(error) = stood {
            warn_failure("the page's password fields are not over the canvas", &error);
        }
    }

    /// Bring `field`'s input to what the window told of it.
    fn show(&self, field: &FieldInput, told: &FillableField) -> Result<(), JsValue> {
        let element = &field.element;
        let kind = if told.protected { "password" } else { "text" };
        if element.type_() != kind {
            element.set_type(kind);
        }
        let style = element.style();
        if let Some(shown) = told.shown
            && field.place.replace(shown) != shown
        {
            set_place(element, shown.origin.x, shown.origin.y);
            for (property, value) in [
                ("left", shown.origin.x),
                ("top", shown.origin.y),
                ("width", shown.size.width),
                ("height", shown.size.height),
            ] {
                style.set_property(property, &pixels(value))?;
            }
        }
        if field.content.replace(told.content) != told.content {
            say_content(element, told.content)?;
        }
        // A hidden element loses the page's focus, and a phone's keyboard
        // with it: a focused field that is scrolled away stays, out of reach.
        let (display, reach) = match (told.shown, told.focused) {
            (Some(_), _) => ("block", "auto"),
            (None, true) => ("block", "none"),
            (None, false) => ("none", "none"),
        };
        style.set_property("display", display)?;
        style.set_property("pointer-events", reach)?;
        let changed = *field.text.borrow() != told.text;
        if changed {
            field.text.borrow_mut().clone_from(&told.text);
            // The browser may have put a saved text in that it does not let
            // the page read before the user touches it: an input is written
            // only when its field's text moved.
            if !self.field.serves(element) && element.value() != told.text {
                element.set_value(&told.text);
            }
        }
        Ok(())
    }

    fn make_form(
        &self,
        id: AutofillFormId,
        layer: &web_sys::HtmlElement,
    ) -> Result<PageForm, JsValue> {
        let document = (self.canvas.owner_document())
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let element: web_sys::HtmlFormElement = document.create_element("form")?.unchecked_into();
        element.style().set_property("display", "contents")?;
        element.set_no_validate(true);
        element.set_method("post");
        element.set_action("#");
        let submit =
            CanvasListener::install(element.as_ref(), "submit", &self.accepting, |event| {
                event.prevent_default();
            })
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        layer.append_child(&element)?;
        Ok(PageForm {
            id,
            element,
            fields: Vec::new(),
            unsaved: false,
            _submit: submit,
        })
    }

    fn make_input(&self, told: &FillableField) -> Result<Rc<FieldInput>, JsValue> {
        let document = (self.canvas.owner_document())
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let element: web_sys::HtmlInputElement = document.create_element("input")?.unchecked_into();
        for (name, value) in [
            ("autocapitalize", "off"),
            ("autocorrect", "off"),
            ("spellcheck", "false"),
            // The window moves the focus between its fields.
            ("tabindex", "-1"),
        ] {
            element.set_attribute(name, value)?;
        }
        let style = element.style();
        for (property, value) in [
            ("position", "absolute"),
            ("cursor", "inherit"),
            ("box-sizing", "border-box"),
            ("margin", "0"),
            ("padding", "0"),
            ("border", "0"),
            ("outline", "none"),
            ("appearance", "none"),
            ("background", "transparent"),
            ("color", "transparent"),
            ("-webkit-text-fill-color", "transparent"),
            ("caret-color", "transparent"),
            ("forced-color-adjust", "none"),
            ("touch-action", "none"),
            ("font-size", EDITOR_FONT_SIZE),
        ] {
            style.set_property(property, value)?;
        }
        say_content(&element, told.content)?;
        self.hide_from_readers(&element);
        element.set_value(&told.text);
        let field = Rc::new(FieldInput {
            id: told.id,
            content: Cell::new(told.content),
            element,
            place: Cell::new(Bounds::default()),
            text: RefCell::new(told.text.clone()),
            listeners: RefCell::default(),
        });
        let mut listeners = self.listen(&field)?;
        // WebKit's gesture events cannot be made again for the canvas.
        listeners.extend(
            (self.heard)
                .on_kinds(&field.element, &self.accepting, |kind| {
                    kind.starts_with("gesture")
                })
                .map_err(|error| JsValue::from_str(&error.to_string()))?,
        );
        *field.listeners.borrow_mut() = listeners;
        // After this host's own listeners: a crossing is heard by none behind it.
        relay_pointer(&field.element, &self.canvas, &self.host);
        Ok(field)
    }

    fn listen(&self, field: &Rc<FieldInput>) -> Result<Vec<CanvasListener>, JsValue> {
        type Heard = fn(&WebAutofill, &FieldInput, &web_sys::Event);
        let kinds: [(&'static str, Heard); 9] = [
            // The page may have moved the canvas without a word.
            ("pointerenter", |this, _, _| this.stand()),
            ("mousedown", Self::pressed),
            ("focus", Self::focus_came),
            ("blur", Self::focus_crossed),
            ("input", Self::filled),
            ("change", Self::filled),
            ("keydown", |this, _, event| {
                this.key(event, KeyState::Down(KeyPress::First));
            }),
            ("keyup", |this, _, event| this.key(event, KeyState::Up)),
            // The press was the canvas's, as the click of it is.
            ("click", |_, _, event| event.stop_propagation()),
        ];
        (kinds.into_iter())
            .map(|(kind, heard)| {
                let (this, field_ref) = (self.this.clone(), Rc::downgrade(field));
                CanvasListener::install(
                    field.element.as_ref(),
                    kind,
                    &self.accepting,
                    move |event| {
                        if let (Some(this), Some(field)) = (this.upgrade(), field_ref.upgrade()) {
                            heard(&this, &field, &event);
                        }
                    },
                )
                .map_err(|error| JsValue::from_str(&error.to_string()))
            })
            .collect()
    }

    /// The button went down on the input, after the canvas heard the press.
    /// The caret is the window's to place. The input takes the page's focus
    /// where the press is the field's; what the window draws over the field
    /// gets it as a press on the canvas does.
    fn pressed(&self, field: &FieldInput, event: &web_sys::Event) {
        event.prevent_default();
        let Some(mouse) = event.dyn_ref::<web_sys::MouseEvent>() else {
            return;
        };
        let (at, place) = (pointer_position(mouse), field.place.get().origin);
        let at = Point::new(at.x + place.x, at.y + place.y);
        let lands = !self.field.is_mirrored()
            && (self.target()).is_some_and(|target| target.takes_press(field.id, at));
        if lands {
            focus_unscrolled(&field.element);
        } else {
            focus_unscrolled(&self.canvas);
        }
    }

    /// The input has the page's focus: from a press, from the window, or
    /// from a password manager that is about to fill it.
    fn focus_came(&self, field: &FieldInput, event: &web_sys::Event) {
        // Chromium sends the event alone, with no focus, around a saved text it
        // puts in on its own: that moves nobody's focus.
        if !self.has_page_focus(&field.element) {
            return;
        }
        self.focus_crossed(field, event);
        let mirrored = self.field.is_mirrored();
        if self.focused.get() == Some(field.id) && !mirrored {
            return;
        }
        let taken = (self.target()).is_some_and(|target| target.focus(field.id));
        // A reader's element of the field takes the focus from the canvas.
        if (!taken || mirrored) && self.has_page_focus(&field.element) {
            focus_unscrolled(&self.canvas);
        }
    }

    fn focus_crossed(&self, _: &FieldInput, event: &web_sys::Event) {
        if !self.editor.is_handoff(event) {
            self.editor.sync();
        }
    }

    /// The user, or what fills fields for them, wrote into the input: the
    /// window's own writes send no event. What goes into the served one is the
    /// text input's to read.
    fn filled(&self, field: &FieldInput, _: &web_sys::Event) {
        let element = &field.element;
        let value = element.value();
        if *field.text.borrow() == value {
            return;
        }
        self.note_unsaved(field.id);
        if self.field.serves(element) {
            *field.text.borrow_mut() = value;
            return;
        }
        let Some(target) = self.target() else {
            return;
        };
        target.fill(field.id, &value);
        // The field may have kept its text, or made another of what it got.
        let holds = target.text(field.id).unwrap_or_default();
        if holds != value {
            element.set_value(&holds);
        }
        *field.text.borrow_mut() = holds;
    }

    /// The user typed into the element the focused field is edited through,
    /// which is the tree's while a screen reader reads it.
    pub(super) fn typed_into_focused(&self) {
        if let Some(id) = self.focused.get() {
            self.note_unsaved(id);
        }
    }

    fn note_unsaved(&self, id: AutofillFieldId) {
        if let Ok(mut forms) = self.forms.try_borrow_mut()
            && let Some(form) =
                (forms.iter_mut()).find(|form| form.fields.iter().any(|field| field.id == id))
        {
            form.unsaved = true;
        }
    }

    /// A key on the input is the window's, as on the canvas. A password
    /// manager sends events that name no key, which press none.
    fn key(&self, event: &web_sys::Event, state: KeyState) {
        let names_a_key = (event.dyn_ref::<web_sys::KeyboardEvent>())
            .is_some_and(|event| !event.key().is_empty());
        if names_a_key {
            self.keys.deliver(event, state);
        }
    }

    /// Bring `page` to `told`, its fields in the order they are told in.
    fn show_form(&self, page: &mut PageForm, told: &FillableForm) -> Result<(), JsValue> {
        let mut before = std::mem::take(&mut page.fields);
        let mut next: Option<web_sys::Node> = None;
        let mut fields = Vec::with_capacity(told.fields.len());
        for field in told.fields.iter().rev() {
            let known = before.iter().position(|known| known.id == field.id);
            let input = if let Some(known) = known {
                before.remove(known)
            } else {
                let made = self.make_input(field)?;
                page.element.insert_before(&made.element, next.as_ref())?;
                made
            };
            self.show(&input, field)?;
            next = Some(input.element.clone().into());
            fields.push(input);
        }
        fields.reverse();
        page.fields = fields;
        self.let_go(before.iter());
        for gone in before {
            gone.element.remove();
        }
        Ok(())
    }

    /// The layer the forms stand in, over the canvas from now on.
    fn join(&self) -> Result<web_sys::HtmlElement, JsValue> {
        if let Some(joined) = &*self.joined.borrow() {
            return Ok(joined.layer.clone());
        }
        let document = (self.canvas.owner_document())
            .ok_or_else(|| JsValue::from_str("the canvas has no document"))?;
        let layer: web_sys::HtmlElement = document.create_element("div")?.unchecked_into();
        let style = layer.style();
        for (property, value) in [
            ("position", "fixed"),
            ("margin", "0"),
            // Only the inputs in it take the pointer from the canvas.
            ("pointer-events", "none"),
        ] {
            style.set_property(property, value)?;
        }
        let this = self.this.clone();
        let moved = move || {
            if let Some(this) = this.upgrade() {
                this.stand();
            }
        };
        let viewport = viewport_listeners(&self.accepting, moved.clone())
            .map_err(|error| JsValue::from_str(&error.to_string()))?;
        let joined = Joined {
            _viewport: viewport,
            _style: StyleObserver::try_new(&self.canvas, moved)?,
            leave_canvas: join_canvas(&self.canvas, &self.host)?,
            layer: layer.clone(),
        };
        self.host.append_child(&layer)?;
        *self.joined.borrow_mut() = Some(joined);
        Ok(layer)
    }
}

impl AutofillHost for WebAutofill {
    fn set_target(&self, target: Option<Weak<dyn AutofillTarget>>) {
        if target.is_none() {
            self.retire();
        }
        *self.target.borrow_mut() = target;
    }

    fn show_forms(&self, told: &[FillableForm]) {
        let mut pages = self.forms.take();
        let gone: Vec<PageForm> = pages
            .extract_if(.., |page| !told.iter().any(|form| form.id == page.id))
            .collect();
        self.let_go(gone.iter().flat_map(|page| &page.fields));
        for form in gone {
            form.leave();
        }
        for form in told {
            let known = pages.iter().position(|page| page.id == form.id);
            let index = if let Some(known) = known {
                known
            } else {
                match (self.join()).and_then(|layer| self.make_form(form.id, &layer)) {
                    Ok(made) => pages.push(made),
                    Err(error) => {
                        warn_failure("a form has no fields in the page", &error);
                        continue;
                    }
                }
                pages.len() - 1
            };
            if let Err(error) = self.show_form(&mut pages[index], form) {
                warn_failure("a field has no input in the page", &error);
            }
        }
        self.stand();
        self.focused.set(
            (told.iter().flat_map(|form| &form.fields))
                .find(|field| field.focused)
                .map(|field| field.id),
        );
        if pages.is_empty() {
            drop(self.joined.borrow_mut().take());
        }
        self.put_back(pages);
        self.follow_focus();
    }

    fn submit_form(&self, sent: &FillableForm) {
        let mut pages = self.forms.take();
        if let Some(page) = pages.iter_mut().find(|page| page.id == sent.id) {
            // The application may have cleared a field since: the browser sees
            // what was sent, and the field is as it was after it.
            let mut since = Vec::new();
            for field in &sent.fields {
                let input = page.fields.iter().find(|input| input.id == field.id);
                let Some(element) = input.map(|input| input.element.clone()) else {
                    continue;
                };
                let now = element.value();
                if now != field.text {
                    let selected = (element.selection_start(), element.selection_end());
                    element.set_value(&field.text);
                    since.push((element, now, selected));
                }
            }
            page.submit();
            for (element, now, selected) in since {
                element.set_value(&now);
                if let (Ok(Some(start)), Ok(Some(end))) = selected {
                    let _ = element.set_selection_range(start, end);
                }
            }
        }
        self.put_back(pages);
    }
}

/// What a screen reader that has not asked for the window's own tree calls
/// the field, and what a manager that reads labels goes by.
const fn label(content: Autofill) -> &'static str {
    match content {
        Autofill::Username => "User name",
        Autofill::NewPassword => "New password",
        Autofill::OneTimeCode => "Verification code",
        // An existing one, and any content added later.
        _ => "Password",
    }
}

/// Tell the browser and a manager what `input` is to be filled with.
fn say_content(input: &web_sys::HtmlInputElement, content: Autofill) -> Result<(), JsValue> {
    let token = autofill_token(content);
    for (name, value) in [
        ("name", token),
        ("autocomplete", token),
        ("aria-label", label(content)),
    ] {
        input.set_attribute(name, value)?;
    }
    Ok(())
}
