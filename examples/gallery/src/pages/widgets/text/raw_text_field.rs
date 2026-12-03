use std::rc::Rc;

use flui::geometry::EdgeInsets;
use flui::interaction::FocusNode;
use flui::prelude::*;
use flui::widgets::TextEditingController;

use crate::page::{Page, Story};
use crate::pages::widgets::text::editable_text::{Build, Field};
use crate::pages::{stage, swatch};

shows!(RawTextField);

/// A field over the story's controller and focus node.
fn field(controller: TextEditingController, focus: Rc<FocusNode>) -> RawTextField {
    RawTextField::new(controller).focus_node(focus)
}

/// `field` named `label` for a screen reader: the field has no label slot of its own.
fn named(label: &str, field: RawTextField) -> BoxedView {
    Semantics::new().label(label).child(field).boxed()
}

/// One setting each, with the text its controller starts with.
const SETTINGS: [(&str, (&str, Build)); 6] = [
    (
        "holding text",
        ("Raw field", |controller, focus| {
            named("Note", field(controller, focus))
        }),
    ),
    (
        ".content_padding(12)",
        ("Padded", |controller, focus| {
            named(
                "Title",
                field(controller, focus).content_padding(EdgeInsets::all(12.0)),
            )
        }),
    ),
    (
        ".obscure_text(true)",
        ("secret", |controller, focus| {
            named("Password", field(controller, focus).obscure_text(true))
        }),
    ),
    (
        ".caret_color(..)",
        ("Caret", |controller, focus| {
            named(
                "Name",
                field(controller, focus).caret_color(swatch::SUBJECT),
            )
        }),
    ),
    (
        ".invalid(true)",
        ("Not a number", |controller, focus| {
            named("Amount", field(controller, focus).invalid(true))
        }),
    ),
    (
        ".enabled(false)",
        ("Disabled", |controller, focus| {
            named("Disabled", field(controller, focus).enabled(false))
        }),
    ),
];

pub(super) const PAGE: Page = Page {
    slug: "raw-text-field",
    title: "RawTextField",
    summary: "A text field with no theme: EditableText with a focus node of its own, a tap to focus and padding.",
    shows: SHOWS,
    stories: &[Story {
        name: "One setting each, named by a Semantics label",
        build: || {
            stage::cases(400.0, &SETTINGS, |(text, build)| {
                Field { text, build }.boxed()
            })
        },
    }],
};
