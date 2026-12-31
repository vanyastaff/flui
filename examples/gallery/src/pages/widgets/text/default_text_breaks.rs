use flui::painting::typography::{Hyphens, TextLanguage, TextSpan, TextStyle, WordBreak};
use flui::prelude::*;

use crate::page::{Page, Story};
use crate::pages::stage;

shows!(DefaultTextBreaks);

/// The languages of one screen, each text in its own.
fn screen() -> impl IntoView {
    let german: TextLanguage = "de".parse().expect("a tag");
    let german = TextStyle::new().with_language(german);
    Column::new((
        Text::new("대한민국의 공용어는 한국어이다"),
        Text::new("今日はとても良い天気です"),
        Text::rich(TextSpan::styled(
            "Donaudampfschifffahrtsgesellschaft",
            german,
        )),
    ))
}

pub(super) const PAGE: Page = Page {
    slug: "default-text-breaks",
    title: "DefaultTextBreaks",
    summary: "Says once, for every text below it, inside which words a line may end.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "Korean by words, Japanese by characters, German with hyphens",
            build: || {
                stage::cases(
                    120.0,
                    &[
                        ("Normal, Manual", (WordBreak::Normal, Hyphens::Manual)),
                        ("KeepHangul, Auto", (WordBreak::KeepHangul, Hyphens::Auto)),
                    ],
                    |(word_break, hyphens)| {
                        DefaultTextBreaks::new(screen())
                            .word_break(word_break)
                            .hyphens(hyphens)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "A text that names one keeps it and takes the other",
            build: || {
                let own = Text::new("대한민국의 공용어는 한국어이다").word_break(WordBreak::Normal);
                let breaks = DefaultTextBreaks::new(own).word_break(WordBreak::KeepHangul);
                stage::left(SizedBox::width(120.0).child(breaks))
            },
        },
    ],
};
