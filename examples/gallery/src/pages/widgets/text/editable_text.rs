use std::rc::Rc;

use flui::interaction::FocusNode;
use flui::prelude::*;
use flui::widgets::TextEditingController;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(EditableText);

/// A field `build` makes from a controller holding `text` and a focus node, both owned by
/// the story's state so a rebuild keeps what was typed.
#[derive(Clone, StatefulView)]
pub(in crate::pages::widgets) struct Field {
    pub(in crate::pages::widgets) text: &'static str,
    pub(in crate::pages::widgets) build: Build,
}

pub(in crate::pages::widgets) struct Owned {
    controller: TextEditingController,
    focus_node: Rc<FocusNode>,
}

impl StatefulView for Field {
    type State = Owned;

    fn create_state(&self, _ctx: &dyn LifecycleContext) -> Self::State {
        Owned {
            controller: TextEditingController::with_text(self.text),
            focus_node: FocusNode::new(),
        }
    }
}

impl ViewState<Field> for Owned {
    fn build(&self, view: &Field, _ctx: &dyn BuildContext) -> impl IntoView {
        SizedBox::width(240.0).child((view.build)(
            self.controller.clone(),
            Rc::clone(&self.focus_node),
        ))
    }
}

/// A field as code builds it.
pub(in crate::pages::widgets) type Build = fn(TextEditingController, Rc<FocusNode>) -> BoxedView;

/// One setting each, with the text its controller starts with.
const SETTINGS: [(&str, (&str, Build)); 7] = [
    (
        "holding text",
        ("Editable", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Note")
                .boxed()
        }),
    ),
    (
        ".placeholder(..)",
        ("", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Search")
                .placeholder("Search mail")
                .boxed()
        }),
    ),
    (
        ".obscure_text(true)",
        ("secret", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Password")
                .obscure_text(true)
                .boxed()
        }),
    ),
    (
        ".obscuring_character('*')",
        ("secret", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("PIN")
                .obscure_text(true)
                .obscuring_character('*')
                .boxed()
        }),
    ),
    (
        ".caret_color(..)",
        ("Caret", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Name")
                .caret_color(swatch::SUBJECT)
                .boxed()
        }),
    ),
    (
        ".invalid(true)",
        ("Not an address", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Email")
                .invalid(true)
                .boxed()
        }),
    ),
    (
        ".enabled(false)",
        ("Disabled", |controller, focus| {
            EditableText::new(controller, focus)
                .semantic_label("Disabled")
                .enabled(false)
                .boxed()
        }),
    ),
];

pub(super) const PAGE: Page = Page {
    slug: "editable-text",
    title: "EditableText",
    summary: "Edits one run of text with no decoration: the input session, caret and selection a field builds on.",
    shows: SHOWS,
    stories: &[Story {
        name: "One setting each",
        build: || {
            stage::cases(400.0, &SETTINGS, |(text, build)| {
                Field { text, build }.boxed()
            })
        },
    }],
};
