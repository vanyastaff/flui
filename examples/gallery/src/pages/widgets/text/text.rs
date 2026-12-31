use flui::foundation::TextDirection;
use flui::painting::styling::LinearGradient;
use flui::painting::typography::{
    BaselineShift, FontStyle, FontWeight, Hyphens, TextAlign, TextDecoration, TextIndent,
    TextLanguage, TextOverflow, TextSpan, TextStyle, TextWrap, WordBreak,
};
use flui::prelude::*;
use flui::widgets::TextCut;

use crate::page::{Page, Story};
use crate::pages::{stage, swatch};

shows!(LinkedText, Text);

/// A paragraph long enough to wrap in a cell.
pub(super) const PARAGRAPH: &str =
    "A paragraph long enough to wrap onto a second and a third line.";

/// A style as code writes it.
type Styled = fn() -> TextStyle;

/// One style field each.
const STYLES: [(&str, Styled); 8] = [
    (".with_font_size(24.0)", || {
        TextStyle::new().with_font_size(24.0)
    }),
    (".with_font_weight(FontWeight::BOLD)", || {
        TextStyle::new().with_font_weight(FontWeight::BOLD)
    }),
    (".with_font_style(FontStyle::Italic)", || {
        TextStyle::new().with_font_style(FontStyle::Italic)
    }),
    (".with_color(..)", || {
        TextStyle::new().with_color(swatch::SUBJECT)
    }),
    (".with_gradient(LinearGradient::horizontal(..))", || {
        TextStyle::new().with_gradient(LinearGradient::horizontal([swatch::SUBJECT, swatch::OTHER]))
    }),
    (".with_letter_spacing(4.0)", || {
        TextStyle::new().with_letter_spacing(4.0)
    }),
    (".with_height(2.0)", || TextStyle::new().with_height(2.0)),
    (".with_decoration(TextDecoration::UNDERLINE)", || {
        TextStyle::new().with_decoration(TextDecoration::UNDERLINE)
    }),
];

/// Every alignment, `Justify` included.
pub(super) const ALIGNS: [(&str, TextAlign); 6] = [
    ("TextAlign::Start", TextAlign::Start),
    ("TextAlign::End", TextAlign::End),
    ("TextAlign::Left", TextAlign::Left),
    ("TextAlign::Right", TextAlign::Right),
    ("TextAlign::Center", TextAlign::Center),
    ("TextAlign::Justify", TextAlign::Justify),
];

/// Every way to treat what a box cannot show; what `Visible` lets past its cell covers nothing
/// where it comes last.
const OVERFLOWS: [(&str, TextOverflow); 5] = [
    ("TextOverflow::Clip", TextOverflow::Clip),
    ("TextOverflow::Ellipsis", TextOverflow::Ellipsis),
    ("TextOverflow::StartEllipsis", TextOverflow::StartEllipsis),
    ("TextOverflow::MiddleEllipsis", TextOverflow::MiddleEllipsis),
    ("TextOverflow::Visible", TextOverflow::Visible),
];

/// A text that counts the times its link opens.
#[derive(Clone, StatefulView)]
struct Linked;

struct Opened(Signal<u32>);

impl StatefulView for Linked {
    type State = Opened;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        Opened(ctx.signal(0))
    }
}

impl ViewState<Linked> for Opened {
    fn build(&self, _view: &Linked, ctx: &dyn BuildContext) -> impl IntoView {
        let opened = self.0;
        let count = opened.get(ctx);
        let link: LinkedText = Text::rich(
            TextSpan::new("the FLUI repository")
                .with_link("https://github.com/vanyastaff/flui")
                .with_style(TextStyle::new().with_decoration(TextDecoration::UNDERLINE)),
        )
        .on_link(move |ctx, _link| opened.update(ctx, |count| *count += 1));
        Column::new((link, Text::new(format!("Opened {count} times")))).spacing(8.0)
    }
}

/// A text of two lines at most, with a link that shows the rest while there is one, and the two
/// lines again after it.
#[derive(Clone, StatefulView)]
struct ReadMore {
    text: &'static str,
}

struct ReadMoreState {
    cut: TextCut,
    is_open: Signal<bool>,
}

impl StatefulView for ReadMore {
    type State = ReadMoreState;

    fn create_state(&self, ctx: &dyn LifecycleContext) -> Self::State {
        ReadMoreState {
            cut: TextCut::new(ctx),
            is_open: ctx.signal(false),
        }
    }
}

impl ViewState<ReadMore> for ReadMoreState {
    fn build(&self, view: &ReadMore, ctx: &dyn BuildContext) -> impl IntoView {
        let (switch, is_open) = (self.is_open, self.is_open.get(ctx));
        let text = Text::new(view.text)
            .max_lines(if is_open { 0 } else { 2 })
            .overflow(TextOverflow::Ellipsis)
            .report_cut(&self.cut);
        let mut column = vec![text.boxed()];
        if is_open || self.cut.is_cut(ctx) {
            let label = if is_open { "Show less" } else { "Show more" };
            let link = TextSpan::new(label).with_link("app://more");
            let link = Text::rich(link).on_link(move |ctx, _link| switch.set(ctx, !is_open));
            column.push(link.boxed());
        }
        Column::new(column).cross_axis_alignment(CrossAxisAlignment::Start)
    }
}

pub(super) const PAGE: Page = Page {
    slug: "text",
    title: "Text",
    summary: "Draws a run of text in the ambient style, which its own style overrides field by field.",
    shows: SHOWS,
    stories: &[
        Story {
            name: "In the ambient style",
            build: || stage::left(Text::new("The quick brown fox")),
        },
        Story {
            name: "A style of its own, one field each",
            build: || {
                stage::cases(400.0, &STYLES, |style| {
                    Text::new("Hxgy fox").style(style()).boxed()
                })
            },
        },
        Story {
            name: "Every alignment in a 240 wide cell",
            build: || {
                stage::cases(240.0, &ALIGNS, |align| {
                    Text::new(PARAGRAPH).align(align).boxed()
                })
            },
        },
        Story {
            name: "Right to left, where Start is the right edge",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("TextDirection::Ltr", TextDirection::Ltr),
                        ("TextDirection::Rtl", TextDirection::Rtl),
                    ],
                    |direction| {
                        Text::new(PARAGRAPH)
                            .direction(direction)
                            .align(TextAlign::Start)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "At most one and two lines",
            build: || {
                stage::cases(
                    240.0,
                    &[(".max_lines(1)", 1), (".max_lines(2)", 2)],
                    |lines| Text::new(PARAGRAPH).max_lines(lines).boxed(),
                )
            },
        },
        Story {
            name: "A line with no room, under each overflow",
            build: || {
                stage::cases(240.0, &OVERFLOWS, |overflow| {
                    Text::new(PARAGRAPH)
                        .wrap(TextWrap::NoWrap)
                        .overflow(overflow)
                        .boxed()
                })
            },
        },
        Story {
            name: "A heading, wrapped and balanced",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("TextWrap::Wrap", TextWrap::Wrap),
                        ("TextWrap::Balance", TextWrap::Balance),
                    ],
                    |wrap| {
                        Text::new("Every line is about as long as the others are")
                            .wrap(wrap)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "Paragraphs whose lines stand in",
            build: || {
                stage::cases(
                    240.0,
                    &[
                        ("TextIndent::FirstLine(2.0)", TextIndent::FirstLine(2.0)),
                        (
                            "TextIndent::EachParagraph(2.0)",
                            TextIndent::EachParagraph(2.0),
                        ),
                        ("TextIndent::Hanging(2.0)", TextIndent::Hanging(2.0)),
                    ],
                    |indent| {
                        Text::new(format!("{PARAGRAPH}\n{PARAGRAPH}"))
                            .indent(indent)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "A word that breaks at its soft hyphens, shown and hidden",
            build: || {
                stage::cases(
                    70.0,
                    &[
                        ("Hyphens::Manual", Hyphens::Manual),
                        ("Hyphens::Hidden", Hyphens::Hidden),
                    ],
                    |hyphens| Text::new("inter\u{ad}national").hyphens(hyphens).boxed(),
                )
            },
        },
        Story {
            name: "A word that breaks where its language says",
            build: || {
                let language: TextLanguage = "en".parse().expect("a tag");
                let english = TextStyle::new().with_language(language);
                stage::cases(
                    70.0,
                    &[
                        ("Hyphens::Manual", Hyphens::Manual),
                        ("Hyphens::Auto", Hyphens::Auto),
                    ],
                    |hyphens| {
                        Text::new("international")
                            .style(english.clone())
                            .hyphens(hyphens)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "Korean and Chinese, by characters and by words",
            build: || {
                stage::cases(
                    110.0,
                    &[
                        ("WordBreak::Normal", WordBreak::Normal),
                        ("WordBreak::KeepHangul", WordBreak::KeepHangul),
                        ("WordBreak::KeepAll", WordBreak::KeepAll),
                    ],
                    |word_break| {
                        Text::new("대한민국의 국어는 한국어이다\n文字處理的 基本單位是字")
                            .word_break(word_break)
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "As many lines as a box 48 high holds",
            build: || {
                stage::cases(
                    160.0,
                    &[
                        ("TextOverflow::Clip", TextOverflow::Clip),
                        ("TextOverflow::Ellipsis", TextOverflow::Ellipsis),
                    ],
                    |overflow| {
                        SizedBox::height(48.0)
                            .child(Text::new(PARAGRAPH).overflow(overflow))
                            .boxed()
                    },
                )
            },
        },
        Story {
            name: "Spans with styles of their own",
            build: || {
                stage::left(Text::rich(TextSpan::with_children(vec![
                    TextSpan::new("Plain, "),
                    TextSpan::styled(
                        "bold, ",
                        TextStyle::new().with_font_weight(FontWeight::BOLD),
                    ),
                    TextSpan::styled("colored ", TextStyle::new().with_color(swatch::SUBJECT)),
                    TextSpan::styled("and large", TextStyle::new().with_font_size(24.0)),
                ])))
            },
        },
        Story {
            name: "A footnote mark, a subscript and a phrase shifted by hand",
            build: || {
                let shifted = |text: &'static str, shift| {
                    TextSpan::styled(text, TextStyle::new().with_baseline_shift(shift))
                };
                stage::left(Text::rich(TextSpan::with_children(vec![
                    TextSpan::new("A claim"),
                    shifted("7", BaselineShift::Superscript),
                    TextSpan::new(" about H"),
                    shifted("2", BaselineShift::Subscript),
                    TextSpan::new("O, "),
                    shifted("raised", BaselineShift::Em(0.25)),
                ])))
            },
        },
        Story {
            name: "A link that shows the rest, only under the text that is cut",
            build: || {
                stage::cases(
                    160.0,
                    &[("Cut", PARAGRAPH), ("Whole", "Two words")],
                    |text| ReadMore { text }.boxed(),
                )
            },
        },
        Story {
            name: "A link span and the times it opened",
            build: || stage::left(Linked),
        },
    ],
};
