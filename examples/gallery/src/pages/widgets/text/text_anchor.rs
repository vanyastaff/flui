use flui::painting::AlignmentDirectional;
use flui::prelude::*;
use flui::widgets::{AnchoredText, LeaderPart, TextAnchor, TextAnchorGeometry};

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

use super::text::PARAGRAPH;

shows!(TextAnchorObserver, TextFollower);

/// The bytes of `word` in [`PARAGRAPH`].
fn place_of(word: &str) -> AnchoredText {
    let start = PARAGRAPH.find(word).unwrap_or_default();
    AnchoredText::Range(start..start + word.len())
}

/// A report, in words.
fn reported(place: Option<TextAnchorGeometry>) -> String {
    let Some(place) = place else {
        return "no place".to_owned();
    };
    let boxes = place.parts.fragments.len();
    format!(
        "{:.0} by {:.0} over {boxes} {}",
        place.bounds.width(),
        place.bounds.height(),
        if boxes == 1 { "box" } else { "boxes" }
    )
}

/// A paragraph with a line under one phrase and a dot after its end, in a column whose width the
/// story sets, and what the observer of the phrase reported last.
#[component]
fn Marked(
    ctx: &dyn BuildContext,
    phrase: &'static str,
    width: f64,
    #[state(TextAnchor::new())] anchor: &TextAnchor,
    #[state(ctx.signal("nothing yet".to_owned()))] last: Signal<String>,
) -> impl IntoView {
    let over = |follower: TextFollower| Positioned::new(follower).left(0.0).top(0.0).boxed();
    let line = TextFollower::new(anchor, stage::tile(swatch::OTHER, 24.0, 3.0));
    let dot = TextFollower::new(anchor, stage::tile(swatch::SUBJECT, 6.0, 6.0))
        .part(LeaderPart::End)
        .leader_point(AlignmentDirectional::TOP_END)
        .child_point(AlignmentDirectional::CENTER_START);
    let text = Text::new(PARAGRAPH).anchor(anchor, place_of(phrase));
    Column::new((
        TextAnchorObserver::new(
            anchor,
            move |ctx, place| last.set(ctx, reported(place)),
            SizedBox::width(width).child(Stack::new(vec![text.boxed(), over(line), over(dot)])),
        ),
        Text::new(format!("Reported: {}", last.get(ctx))),
    ))
    .cross_axis_alignment(CrossAxisAlignment::Start)
}

pub(super) const PAGE: Page = Page {
    slug: "text-anchor",
    title: "TextAnchor",
    summary: "Names a place in a text, for a widget that stands by it and an observer that reports it.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "A line under a word and a dot past its end, each a TextFollower",
            build: || {
                Marked {
                    phrase: "paragraph",
                    width: 280.0,
                }
                .boxed()
            },
        },
        Story {
            name: "A phrase that wraps: one rectangle over its boxes, and its end on the last line",
            build: || {
                Marked {
                    phrase: "enough to wrap onto a second",
                    width: 160.0,
                }
                .boxed()
            },
        },
    ],
};
