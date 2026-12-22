use flui::geometry::EdgeInsets;
use flui::platform::text_store::{TextInputOptions, TextInputPurpose};
use flui::prelude::*;
use flui::widgets::FieldLines;

use crate::page::{Page, Story};
use crate::pages::widgets::text::editable_text::{Build, Field, Wiring};
use crate::pages::{stage, swatch};

shows!(RawTextField);

/// A field over the story's controller and focus node.
fn field(wiring: Wiring) -> RawTextField {
    RawTextField::new(wiring.controller).focus_node(wiring.focus)
}

/// `field` named `label` for a screen reader: the field has no label slot of its own.
fn named(label: &str, field: RawTextField) -> BoxedView {
    Semantics::new().label(label).child(field).boxed()
}

/// One setting each, with the text its controller starts with.
const SETTINGS: [(&str, (&str, Build)); 11] = [
    (
        "holding text",
        ("Raw field", |wiring| named("Note", field(wiring))),
    ),
    (
        ".content_padding(12)",
        ("Padded", |wiring| {
            named(
                "Title",
                field(wiring).content_padding(EdgeInsets::all(12.0)),
            )
        }),
    ),
    (
        ".identifier(..)",
        ("Identified", |wiring| {
            named("Code", field(wiring).identifier("raw-code-field"))
        }),
    ),
    (
        ".lines(FieldLines::many(2..=4))",
        ("Two lines at rest\nand four at most", |wiring| {
            named("Comment", field(wiring).lines(FieldLines::many(2..=4)))
        }),
    ),
    (
        ".obscure_text(true)",
        ("secret", |wiring| {
            named("Password", field(wiring).obscure_text(true))
        }),
    ),
    (
        ".caret_color(..)",
        ("Caret", |wiring| {
            named("Name", field(wiring).caret_color(swatch::SUBJECT))
        }),
    ),
    (
        ".caret_height(28.0)",
        ("Tall caret", |wiring| {
            named("Heading", field(wiring).caret_height(28.0))
        }),
    ),
    (
        ".text_input(Phone)",
        ("555 0100", |wiring| {
            named(
                "Phone",
                field(wiring).text_input(TextInputOptions::new(TextInputPurpose::Phone)),
            )
        }),
    ),
    (
        ".invalid(true)",
        ("Not a number", |wiring| {
            named("Amount", field(wiring).invalid(true))
        }),
    ),
    (
        ".enabled(false)",
        ("Disabled", |wiring| {
            named("Disabled", field(wiring).enabled(false))
        }),
    ),
    (
        ".autofocus(true)",
        ("Focused at mount", |wiring| {
            named("First field", field(wiring).autofocus(true))
        }),
    ),
];

/// A field whose callbacks write what they heard into the lines below it.
fn echoing(wiring: Wiring) -> BoxedView {
    let (typed, submitted) = (wiring.typed, wiring.submitted);
    named(
        "Echo",
        field(wiring)
            .identifier("raw-echo")
            .on_changed(move |ctx, text: &str| typed.update(ctx, |line| text.clone_into(line)))
            .on_submitted(move |ctx, text: &str| {
                submitted.update(ctx, |line| text.clone_into(line))
            }),
    )
}

pub(super) const PAGE: Page = Page {
    slug: "raw-text-field",
    title: "RawTextField",
    summary: "A text field with no theme: EditableText with a focus node of its own, a tap to focus and padding.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "One setting each, named by a Semantics label",
            build: || {
                stage::cases(400.0, &SETTINGS, |(text, build)| {
                    Field {
                        text,
                        build,
                        echoes: false,
                    }
                    .boxed()
                })
            },
        },
        Story {
            name: "What its change and submit callbacks hear",
            build: || {
                stage::left(Field {
                    text: "",
                    build: echoing,
                    echoes: true,
                })
            },
        },
    ],
};
