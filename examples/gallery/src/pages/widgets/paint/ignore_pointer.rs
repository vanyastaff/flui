use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(IgnorePointer);

/// A button that counts its presses, under an `IgnorePointer`.
#[derive(Clone, StatefulView)]
struct Counted {
    ignoring: bool,
}

struct Presses(Signal<u32>);

impl StatefulView for Counted {
    type State = Presses;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Presses(ctx.signal(0))
    }
}

impl ViewState<Counted> for Presses {
    fn build(&self, view: &Counted, ctx: &dyn BuildContext) -> impl IntoView {
        let presses = self.0;
        let count = presses.get(ctx);
        stage::left(
            IgnorePointer::new().ignoring(view.ignoring).child(
                FilledButton::new(Text::new(format!("Pressed {count} times")))
                    .on_pressed(move |ctx| presses.update(ctx, |count| *count += 1)),
            ),
        )
    }
}

pub(super) const PAGE: Page = Page {
    slug: "ignore-pointer",
    title: "IgnorePointer",
    summary: "Lays out and paints its child, and lets no pointer reach it.",
    shows: SHOWS,
    stories: &[Story {
        name: "A button that counts its presses, reached by the pointer and not",
        build: || {
            stage::cases(
                200.0,
                &[("IgnorePointer::new()", true), (".ignoring(false)", false)],
                |ignoring| Counted { ignoring }.boxed(),
            )
        },
    }],
};
