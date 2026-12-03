use std::time::Duration;

use flui::painting::typography::{FontWeight, TextAlign, TextStyle};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::widgets::text::text::PARAGRAPH;
use crate::pages::{stage, swatch};

shows!(AnimatedDefaultTextStyle);

/// The label of the button that switches the style.
const NEXT_STYLE: &str = "Next style";

/// Text under an animated style, and a button that switches between two styles.
#[derive(Clone, StatefulView)]
struct Switching;

struct Large(Signal<bool>);

impl StatefulView for Switching {
    type State = Large;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Large(ctx.signal(false))
    }
}

impl ViewState<Switching> for Large {
    fn build(&self, _view: &Switching, ctx: &dyn BuildContext) -> impl IntoView {
        let large = self.0;
        let style = if large.get(ctx) {
            TextStyle::new()
                .with_font_size(32.0)
                .with_font_weight(FontWeight::BOLD)
                .with_color(swatch::SUBJECT)
        } else {
            TextStyle::new()
                .with_font_size(16.0)
                .with_color(swatch::LINE)
        };
        Column::new((
            FilledButton::new(Text::new(NEXT_STYLE))
                .on_pressed(move |ctx| large.update(ctx, |large| *large = !*large)),
            SizedBox::height(48.0).child(
                AnimatedDefaultTextStyle::new(style, Text::new("Inbox"))
                    .duration(Duration::from_millis(600)),
            ),
        ))
        .spacing(8.0)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "animated-default-text-style",
    title: "AnimatedDefaultTextStyle",
    summary: "Gives the text below it a style, and animates to each new style it is given.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Size, weight and color animated at a press",
            build: || stage::left(Switching),
        },
        Story {
            name: "An alignment and a line limit, applied at once",
            build: || {
                stage::left(
                    SizedBox::width(240.0).child(
                        AnimatedDefaultTextStyle::new(TextStyle::new(), Text::new(PARAGRAPH))
                            .text_align(TextAlign::Center)
                            .max_lines(2),
                    ),
                )
            },
        },
    ],
};
