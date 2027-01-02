# ADR-0647: A window tells its host of every field a password manager may fill, and a page holds a real input for each

- **Status:** Accepted (2027-01-02)
- **Date:** 2027-01-02
- **Related:** [ADR-0135](ADR-0135-win32-text-services-hold-the-text-store-on-the-owner-thread.md) (the host the focused field's store is served by), [ADR-0352](ADR-0352-a-text-field-asks-the-input-method-in-one-value-and-acts-on-its-enter-key-itself.md) (a field names what it may be filled with), [ADR-0255](ADR-0255-mobile-and-web-hosts.md) (what the web host puts in the page)
- **Sources:** `bitwarden/clients@625c544e`, `flutter/flutter@76aae2c8`

## Context and problem statement

A field says what the system may fill it with (`TextInputOptions::autofill`), and a host hears it for
the focused field alone. That serves an input method, which edits one field. A password manager fills a
user name and a password at once, often before either has the focus, and offers to save both once the
form they stand in was sent. So a host needs every such field of a window, and which of them belong
together.

In a browser the managers read the page's elements, and a canvas has none: a FLUI sign-in page showed
them nothing. What they ask of an element before they fill it is strict. Bitwarden's login script takes
only fields a person sees: an opacity of at least 0.1 on the field and everything around it, a box of
10 CSS pixels each way, and the field itself as the answer of `document.elementFromPoint` at its centre.

What does a window tell its host about fields it may fill, and what does each host give the system?

## Decision drivers

- Both fields of a form are found and filled whichever of them has the focus.
- The manager the user has works as it is: the browser's own, and an extension's.
- The application writes nothing for it beyond what each field may be filled with and its `Form`.
- A window without such fields pays nothing on a frame.
- A password is handed to the system and shown nowhere else.

## Considered options

1. The window tells the whole list of fillable fields by form; the web host keeps a transparent, real
   `<input>` over each, and sends the pointer on to the canvas.
2. The elements of the accessibility tree, always on for fields with an `Autofill`.
3. A form made as a field takes the focus, its other fields without a size, as Flutter's web engine does.
4. The Credential Management API: the page asks the browser for a login.

## Decision

Chosen option: 1, because it is the only one that gives a manager what it looks for before the user
touches the page, and it needs no tree of the whole screen.

### 1. The contract

`TextStoreHost::autofill` answers the window's `AutofillHost`, none by default. At each commit anchor
(the end of a frame or an event) `TextInputOwner` reads the offered fields and calls
`AutofillHost::show_forms(&[FillableForm])` with all of them when they are not what the host was told
last; the host compares the list with what it showed. A `FillableField` says what it may be filled with,
whether its text is hidden, whether the input method edits it, where it is shown and what it holds. Its
`Debug` names no text.

The host acts through `AutofillTarget`: `fill` replaces a field's text as typing does, under the store's
lock, so a fill inside a frame waits for its end; `focus`, `text` and `takes_press` answer for a field by
its `AutofillFieldId`, which is never used again. An id of a field that is gone does nothing.

A mounted `EditableText` with an `Autofill` offers itself (`TextInputHandle::offer_autofill`, an RAII
`AutofillOffer`) while the user may edit it. Its form is the nearest `Form`; the fields that stand in
none are one form together.

A form is done with when it was sent or is no longer told, and the host then has the system offer to save
it. `FormHandle::save` reads what the fields hold before the application's callbacks run
(`TextInputHandle::read_autofill_form`), and the host gets that copy at the next anchor
(`AutofillHost::submit_form`): an application may clear a password in the press that sends it. A closed
window (`set_target(None)`) offers nothing.

The fields in no `Form` stay one form while one of those told together is left. Two pages of such fields
that overlap during a transition are one form, so a login that should be saved as its page gives way to
another one with fields stands in a `Form`.

The host is told again, with nothing changed, after the window gave its text host a store: a host that
serves a field through an element of its form looks the element up then.

A field whose code fails as it is read stays as it was told, the other fields are told, and the failure
goes on once the anchor is through.

### 2. The page

The web host (`text::web::autofill`) keeps in `flui-text-input` a `<form>` for each form and an `<input>`
for each field: `type` by whether the text is hidden, `autocomplete` and `name` by its `Autofill`, over the
place the field is drawn, its text, caret and background transparent and its opacity 1.
The forms stand in one layer that lies over the canvas as the semantics host does (`owner::web::overlay`):
where the page puts the canvas, in its scale, hidden with it.

- **Pointer events** of an input are dispatched to the canvas again with the offset of the canvas, where
  the press captures the pointer. `pointerenter`, `pointerleave`, `dragenter` and `dragleave` between the
  two are not heard. WebKit's gesture events cannot be made again, so an input hears them with the
  canvas's own listeners.
- **Focus.** A press that lands on the field (`takes_press`) focuses the input inside the press's handler,
  where a phone opens its keyboard. An input that gets the focus otherwise gives its field the focus. The
  focused field's store is served through its input, as through the semantics host's element
  (`FocusedField::name_filled`), so the browser's list of accounts opens under it.
- **A fill** is an `input` or `change` event of an input that no store is served through. An input is
  written only when its field's text changed: Chromium puts a saved login in at load and lets the page
  read it at the user's first touch, and a write before would lose it.
- **A form that was sent**, and one that left with text the user gave it and nobody was offered to keep,
  gets `requestSubmit()`. Text the application put in is not the user's. The `submit` event's
  default is prevented.
- **With the semantics host active** the focused field is edited through that host's element, and the
  inputs are `aria-hidden`; they are filled as before.

### 3. Android

Android's autofill asks a view for a structure of itself and is told by it of every change
(`AutofillManager`, API 26). `FluiView` gives each field as a virtual view with its hint, its place in the
view's pixels and its text, its id the field's own (`FluiAutofill`). Below API 26 the host has no autofill.

`text::android::autofill::AutofillSession` decides what the manager is told, as plain data built for tests
on every host. Android keeps one session for the window, which starts as the user goes into a field and
ends with a commit, where the system offers to save what it was told.

- The view gets the fields and the notices in one call on the Java main thread, the fields first: the
  system asks for the structure after a notice.
- A commit follows a form that was sent, whose sent texts are told before it, and a form the user was in
  that is no longer told. A form nobody went into is not committed: the system follows none such.
- The field a form was sent from is not entered again until the user edits it or goes to another, or the
  system would ask to fill it over its own question whether to save. That holds while the application
  makes its fields read-only, and so untold, during the sign-in.
- A focused field is entered while the window shows it, and left as it goes out of view: the system may end
  its session as the last field it follows is gone.
- The system opens its list of accounts where the field was entered and leaves it there. As the field
  moves the list goes, and it is asked for again once the field stood still for 150 ms.
- A fill arrives on the Java main thread and is applied by the owner, by the field's virtual id. A field
  that left meanwhile takes nothing.
- A view that missed a call is told once more: the form that was to be saved, and how the window stands.
  A changed scale places the fields anew.

### Consequences

- Good, because Chromium's own manager fills, lists and saves logins of a FLUI page with no code of the
  application.
- Good, because one list serves both the page and Android's virtual views.
- Bad, because every pointer event over a fillable field is dispatched twice by the browser.
- Bad, because a field the browser may fill starts no drag to another application: its press is kept from
  the input, which would select and drag its own text.
- Bad, because Chromium offers to save only after a request of the page succeeded since the submission:
  an application that signs in with no request is offered nothing.
- Bad, because on Android two forms of one window share a session: a commit of one ends the other's. A form
  the user is in then starts a new one at once, whose list may cover the question whether to save the first.
- Neutral, because the password is in the page while the field holds it, as on any page with a form.

### Confirmation

`crates/flui-interaction/tests/text_input_autofill.rs` (when the host is told, frames, failures, close),
`crates/flui-widgets/tests/autofill.rs` (both fields before any focus, forms, fields the user cannot edit)
and `crates/flui-native/tests/web_browser/autofill.rs` (what a manager reads and does in the page, its
visibility rule included), and `text::android::autofill::tests` (what the manager is told, in order). The Java
side was run by hand on the framework classes of Android 9, 14 and 15 under Robolectric, never with a
password manager on a device. Whether a manager fills the fields on each system is a row of
[platform parity](../platform-parity.md#text-input).

## Pros and cons of the options

### 1. A transparent input over each field

- Good, because it passes the visibility checks that extensions make, and stays there without a focus.
- Bad, because it lies between the pointer and the canvas.

### 2. The accessibility tree's elements

- Good, because there is one set of elements.
- Bad, because that host has no opacity and takes no pointer, by design, so an extension passes over it;
  changing both for some elements is option 1 inside another owner.
- Bad, because the whole tree would be published for every user of a sign-in page.

### 3. A form made at the focus

- Good, because a page at rest holds nothing.
- Bad, because nothing is filled at load, and a manager that looks for what a person sees finds the focused
  field alone. A password is then saved without its user name.

### 4. Credential Management

- Good, because there is no form.
- Bad, because extensions do not take part, and only Chromium stores a password by it.

## More information

- What Bitwarden calls viewable: `bitwarden/clients@625c544e
  apps/browser/src/autofill/services/dom-element-visibility.service.ts`; its login script asks for such
  fields in `apps/browser/src/autofill/services/autofill.service.ts` (`generateLoginFillScript`).
- Flutter's forms: `flutter/flutter@76aae2c8
  engine/src/flutter/lib/web_ui/lib/src/engine/text_editing/text_editing.dart` (`EngineAutofillForm`).
- Revisit if the browsers let a canvas describe its fields, as `EditContext` does for editing.
