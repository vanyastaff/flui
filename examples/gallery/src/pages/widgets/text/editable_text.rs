use std::rc::Rc;

use flui::interaction::FocusNode;
use flui::painting::typography::TextStyle;
use flui::platform::text_store::{EnterAction, TextInputOptions, TextInputPurpose};
use flui::prelude::*;
use flui::widgets::{FieldLines, SelectionStyle, TextEditingController};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

mod recipients;

shows!(EditableText);

/// What a story's state lends the field it builds: a controller holding the story's text, a
/// focus node, and the lines the field's `on_changed` and `on_submitted` write.
pub(in crate::pages::widgets) struct Wiring {
    pub(in crate::pages::widgets) controller: TextEditingController,
    pub(in crate::pages::widgets) focus: Rc<FocusNode>,
    pub(in crate::pages::widgets) typed: Signal<String>,
    pub(in crate::pages::widgets) submitted: Signal<String>,
}

/// A field as code builds it.
pub(in crate::pages::widgets) type Build = fn(Wiring) -> BoxedView;

/// A field `build` makes from the story's wiring, all of it owned by the story's state so a
/// rebuild keeps what was typed; with `echoes`, the lines its callbacks write below it.
#[derive(Clone, StatefulView)]
pub(in crate::pages::widgets) struct Field {
    pub(in crate::pages::widgets) text: &'static str,
    pub(in crate::pages::widgets) build: Build,
    pub(in crate::pages::widgets) echoes: bool,
}

pub(in crate::pages::widgets) struct Owned {
    controller: TextEditingController,
    focus: Rc<FocusNode>,
    typed: Signal<String>,
    submitted: Signal<String>,
}

impl StatefulView for Field {
    type State = Owned;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Owned {
            controller: TextEditingController::with_text(self.text),
            focus: FocusNode::new(),
            typed: ctx.signal(String::new()),
            submitted: ctx.signal(String::new()),
        }
    }
}

impl ViewState<Field> for Owned {
    fn build(&self, view: &Field, ctx: &dyn BuildContext) -> impl IntoView {
        let field = SizedBox::width(240.0).child((view.build)(Wiring {
            controller: self.controller.clone(),
            focus: Rc::clone(&self.focus),
            typed: self.typed,
            submitted: self.submitted,
        }));
        if !view.echoes {
            return field.boxed();
        }
        Column::new((
            field,
            Text::new(format!("on_changed heard: {}", self.typed.get(ctx))),
            Text::new(format!("on_submitted heard: {}", self.submitted.get(ctx))),
        ))
        .cross_axis_alignment(CrossAxisAlignment::Start)
        .spacing(4.0)
        .boxed()
    }
}

/// One setting each, with the text its controller starts with.
const SETTINGS: [(&str, (&str, Build)); 16] = [
    (
        "holding text",
        ("Editable", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Note")
                .boxed()
        }),
    ),
    (
        ".placeholder(..)",
        ("", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Search")
                .placeholder("Search mail")
                .boxed()
        }),
    ),
    (
        ".lines(FieldLines::many(3..=5))",
        (
            "A comment of a few lines: it wraps where the field ends,\n\nkeeps its breaks and scrolls past its fifth line.",
            |field| {
                EditableText::new(field.controller, field.focus)
                    .semantic_label("Comment")
                    .lines(FieldLines::many(3..=5))
                    .boxed()
            },
        ),
    ),
    (
        ".semantic_hint(..)",
        ("Hinted", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Subject")
                .semantic_hint("A few words")
                .boxed()
        }),
    ),
    (
        ".required(true)",
        ("Required", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Recipient")
                .required(true)
                .boxed()
        }),
    ),
    (
        ".identifier(..)",
        ("Identified", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Code")
                .identifier("code-field")
                .boxed()
        }),
    ),
    (
        ".obscure_text(true)",
        ("secret", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Password")
                .obscure_text(true)
                .boxed()
        }),
    ),
    (
        ".obscuring_character('*')",
        ("secret", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("PIN")
                .obscure_text(true)
                .obscuring_character('*')
                .boxed()
        }),
    ),
    (
        ".caret_color(..)",
        ("Caret", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Name")
                .caret_color(swatch::SUBJECT)
                .boxed()
        }),
    ),
    (
        ".caret_height(28.0)",
        ("Tall caret", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Title")
                .caret_height(28.0)
                .boxed()
        }),
    ),
    (
        ".selection_style(..)",
        ("Highlight", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Tag")
                .selection_style(SelectionStyle::new(swatch::SUBJECT, swatch::OTHER))
                .boxed()
        }),
    ),
    (
        ".text_style(..)",
        ("Large type", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Heading")
                .text_style(
                    TextStyle::new()
                        .with_font_size(24.0)
                        .with_color(swatch::SUBJECT),
                )
                .boxed()
        }),
    ),
    (
        ".text_input(Email)",
        ("a@b.c", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Email")
                .text_input(TextInputOptions::new(TextInputPurpose::Email))
                .boxed()
        }),
    ),
    (
        ".invalid(true)",
        ("Not an address", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Address")
                .invalid(true)
                .boxed()
        }),
    ),
    (
        ".enabled(false)",
        ("Disabled", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("Disabled")
                .enabled(false)
                .boxed()
        }),
    ),
    (
        ".autofocus(true)",
        ("Focused at mount", |field| {
            EditableText::new(field.controller, field.focus)
                .semantic_label("First field")
                .autofocus(true)
                .boxed()
        }),
    ),
];

/// A field whose callbacks write what they heard into the lines below it.
fn echoing(field: Wiring) -> BoxedView {
    let Wiring {
        controller,
        focus,
        typed,
        submitted,
    } = field;
    EditableText::new(controller, focus)
        .semantic_label("Echo")
        .identifier("echo")
        .on_changed(move |ctx, text: &str| typed.update(ctx, |line| text.clone_into(line)))
        .on_submitted(move |ctx, text: &str| submitted.update(ctx, |line| text.clone_into(line)))
        .boxed()
}

/// A message that grows with its text: its Enter key sends it, and Shift with Enter breaks the
/// line.
fn message(field: Wiring) -> BoxedView {
    let Wiring {
        controller,
        focus,
        typed,
        submitted,
    } = field;
    EditableText::new(controller, focus)
        .semantic_label("Message")
        .lines(FieldLines::many(..=6))
        .text_input(TextInputOptions::TEXT.enter_action(EnterAction::SendMessage))
        .on_changed(move |ctx, text: &str| typed.update(ctx, |line| text.clone_into(line)))
        .on_submitted(move |ctx, text: &str| submitted.update(ctx, |line| text.clone_into(line)))
        .boxed()
}

pub(super) const PAGE: Page = Page {
    slug: "editable-text",
    title: "EditableText",
    summary: "Edits text of one line or of many with no decoration: the input session, caret and selection a field builds on.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "One setting each",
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
        Story {
            name: "Chips: people inserted, removed by their own button and undone",
            build: || stage::left(recipients::Recipients),
        },
        Story {
            name: "Many lines whose Enter key sends",
            build: || {
                stage::left(Field {
                    text: "Shift+Enter breaks\nthe line",
                    build: message,
                    echoes: true,
                })
            },
        },
    ],
};
