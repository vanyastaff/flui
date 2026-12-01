//! `flui_material::TextFormField` in a mounted `Form`: the field's error
//! reaches the `InputDecorator`'s error line, and a valid value takes it away.

use std::rc::Rc;

use flui_material::{InputDecoration, TextFormField, Theme, ThemeData};
use flui_sdk::interaction::FocusNode;
use flui_sdk::widgets::{Form, FormHandle};
use flui_testing::scenario::{TestWindow, Tester, WindowSpec, find, matcher};

fn required(value: &str) -> Option<String> {
    value.is_empty().then(|| "Required".to_owned())
}

/// `validate()` puts the validator's message on the decorator's error line
/// (`decoration.copyWith(errorText: field.errorText)`), and a valid value
/// takes it away again. The value is a key press on the focused field; that
/// the field handled the key is read as the form then validating.
///
/// Fails without the builder writing the field's error into the decoration:
/// nothing renders "Required".
pub fn validator_error_reaches_the_input_decorator_error_line() {
    let form = FormHandle::new();
    let node = FocusNode::with_debug_label("email");
    let mut t = Tester::mount_in(
        Theme::new(
            ThemeData::light(),
            Form::new(
                TextFormField::with_initial_value("")
                    .decoration(InputDecoration {
                        label_text: Some("Email".to_owned()),
                        ..InputDecoration::default()
                    })
                    .validator(|value| required(value))
                    .focus_node(Rc::clone(&node)),
            )
            .handle(form.clone()),
        ),
        TestWindow::new(WindowSpec::new(300, 120)),
    );
    let error = find::text("Required");
    t.expect(&error, matcher::gone());

    assert!(!form.validate());
    t.pump();
    t.expect(&error, matcher::exists());

    let _ = node.request_focus();
    t.pump();
    t.press_keys(&["a"]);
    assert!(form.validate(), "the key press gave the field a value");
    t.pump();
    t.expect(&error, matcher::gone());
    t.finish();
}
