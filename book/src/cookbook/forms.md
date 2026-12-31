# Forms

Flutter counterpart: `Form`, `TextFormField`, `GlobalKey<FormState>`.

A `Form` groups fields that validate, save and reset together. Each field takes a validator that
returns the error to show, or `None` when the value is valid. The form is driven through a
`FormHandle` the state creates, where Flutter uses a `GlobalKey<FormState>`: `submit` runs every
validator and shows each error; when all pass it hands each field's value to its `on_saved`, and
otherwise it moves the focus to the first field that has an error. `validate` and `save` are its two
halves.

The screen below asks for an email address and shows an inline error until it is valid:

```rust
use flui::prelude::*;
use flui::widgets::{AutovalidateMode, Form, FormHandle, RawTextFormField};

#[derive(Clone, StatefulView)]
struct SignUp;

struct SignUpState {
    form: FormHandle,
    saved: Signal<Option<String>>,
}

impl StatefulView for SignUp {
    type State = SignUpState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> SignUpState {
        SignUpState {
            form: FormHandle::new(),
            saved: ctx.signal(None),
        }
    }
}

fn email_error(value: &String) -> Option<String> {
    if value.trim().is_empty() {
        Some("Enter an email address".to_owned())
    } else if !value.contains('@') {
        Some("An email address has an @".to_owned())
    } else {
        None
    }
}

impl ViewState<SignUp> for SignUpState {
    fn build(&self, _view: &SignUp, ctx: &dyn BuildContext) -> impl IntoView {
        let saved = self.saved;
        let form = self.form.clone();
        let status = match saved.get(ctx) {
            Some(email) => format!("Signed up as {email}"),
            None => "Not signed up".to_owned(),
        };
        Form::new(Column::new((
            Semantics::new().label("Email").identifier("email").child(
                RawTextFormField::with_initial_value("")
                    .validator(email_error)
                    .on_saved(move |ctx, value| saved.set(ctx, Some(value.trim().to_owned()))),
            ),
            RawButton::new(Text::new("Sign up")).on_pressed(move |ctx| {
                form.submit(ctx).map(drop)
            }),
            Text::new(status),
        )))
        .handle(self.form.clone())
        .autovalidate_mode(AutovalidateMode::OnUserInteractionIfError)
    }
}
# use flui::testing::scenario::{Tester, find, matcher::{exists, gone}};
# // Submitting the empty form shows the first error and saves nothing.
# let mut t = Tester::mount(SignUp);
# t.tap(&find::button("Sign up"));
# t.expect(&find::text("Enter an email address"), exists());
# t.expect(&find::text("Not signed up"), exists());
# // Nothing is validated before the first submit.
# let mut t = Tester::mount(SignUp);
# t.type_text(&find::id("email"), "ada");
# t.expect(&find::text("An email address has an @"), gone());
# // A value without an @ is refused on submit with the second message.
# t.tap(&find::button("Sign up"));
# t.expect(&find::text("An email address has an @"), exists());
# t.expect(&find::text("Not signed up"), exists());
# // Correcting it clears the error as the user types; submitting saves it.
# t.type_text(&find::id("email"), "ada@example.com");
# t.expect(&find::text("An email address has an @"), gone());
# t.tap(&find::button("Sign up"));
# t.expect(&find::text("Signed up as ada@example.com"), exists());
```

- `submit` runs on the press, so the empty form shows its error only after the user tries to
  submit. The form's `AutovalidateMode::OnUserInteractionIfError` then re-checks its fields on
  every edit while any of them shows an error, so a correction clears it as the user types, but
  no error appears before the first submit. `OnUserInteraction` checks every field from the first
  edit, and `OnUnfocus` when a field loses focus. A mode set on one field instead of the form
  re-checks that field alone.
- `submit` takes the press's `ctx` and hands it to each `on_saved`, which writes the value into a
  signal.
- The error line is part of the field and is announced by screen readers as a live region.
- With the `material` feature, `TextFormField` is the same field drawn with an `InputDecoration`.

The validator runs again on every change only when the autovalidate mode asks; a field that has
never been validated shows no error. `FormHandle::reset` puts every field back to its initial
value and clears the errors.
