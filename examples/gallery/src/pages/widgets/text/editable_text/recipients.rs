//! The story of a field with chips: the people a message goes to, each a placeholder of the
//! field's value.

use std::rc::Rc;

use flui::interaction::FocusNode;
use flui::painting::typography::TextSpan;
use flui::prelude::*;
use flui::widgets::{
    AnimatedBuilder, FieldLines, PlaceholderContent, PlaceholderHandle, TextEditingController,
};

use crate::pages::swatch;

/// One of the people, as the field's value holds them.
struct Recipient {
    name: &'static str,
    address: &'static str,
}

impl PlaceholderContent for Recipient {
    fn build(&self, placeholder: PlaceholderHandle) -> BoxedView {
        let cross = TextSpan::new("\u{d7}").with_semantics_label(format!("Remove {}", self.name));
        let remove = RawButton::new(Text::rich(cross)).on_pressed(move |_ctx| {
            placeholder.remove();
        });
        ColoredBox::new(swatch::GROUND)
            .child(
                Padding::new(EdgeInsets::symmetric(2.0, 8.0)).child(
                    Row::new((Text::new(self.name), remove))
                        .main_axis_size(MainAxisSize::Min)
                        .spacing(6.0),
                ),
            )
            .boxed()
    }
}

/// Whom the story's button adds, in turn.
const PEOPLE: [Recipient; 3] = [
    Recipient {
        name: "Ada",
        address: "ada@example.com",
    },
    Recipient {
        name: "Grace",
        address: "grace@example.com",
    },
    Recipient {
        name: "Edsger",
        address: "edsger@example.com",
    },
];

/// A value addressed to the first two of [`PEOPLE`].
fn addressed() -> TextEditingController {
    let controller = TextEditingController::with_text("To: ");
    add(&controller);
    add(&controller);
    controller
}

/// A field that starts with two people, a button that adds another, and one that undoes the last
/// change; below them, the addresses read back from the value.
#[component]
pub(super) fn Recipients(
    #[state(addressed())] controller: TextEditingController,
    #[state(FocusNode::new())] focus: &Rc<FocusNode>,
) -> impl IntoView {
    let (adds, undoes) = (controller.clone(), controller.clone());
    let read = controller.clone();
    Column::new((
        SizedBox::width(360.0).child(
            EditableText::new(controller.clone(), Rc::clone(focus))
                .semantic_label("Recipients")
                .identifier("recipients")
                .lines(FieldLines::many(..)),
        ),
        Row::new((
            RawButton::new(Text::new("Add a person")).on_pressed(move |_ctx| add(&adds)),
            RawButton::new(Text::new("Undo")).on_pressed(move |_ctx| {
                undoes.undo();
            }),
        ))
        .spacing(12.0),
        AnimatedBuilder::new(controller.listenable(), move || {
            let value = read.value();
            let addresses: Vec<&str> = value
                .placeholders()
                .filter_map(|placeholder| placeholder.content::<Recipient>())
                .map(|recipient| recipient.address)
                .collect();
            Text::new(format!("addresses: {}", addresses.join(", ")))
        }),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
    .spacing(8.0)
}

/// Puts the next of [`PEOPLE`] at the caret.
fn add(controller: &TextEditingController) {
    let count = controller.value().placeholders().len();
    let Recipient { name, address } = PEOPLE[count % PEOPLE.len()];
    controller
        .insert_placeholder(Recipient { name, address })
        .expect("BUG: a process has ids for more people than it can show");
}
