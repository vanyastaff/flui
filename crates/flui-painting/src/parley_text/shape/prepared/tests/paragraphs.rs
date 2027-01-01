//! A paragraph of several lines in a known style against the same one set by Parley.

use super::{Ask, Page, answers, roboto};
use crate::parley_text::shape::{Moved, ParagraphLayout, ParagraphSpec, Purpose};
use crate::text_layout::TextContext;
use crate::typography::{FontWeight, SharedText, TextAlign, TextWrap};
use flui_foundation::TextDirection;

/// Ligatures of two and of three letters, two spaces beside each other, a word with a hyphen in it, a
/// long dash and a word wider than the narrow boxes.
const ENGLISH: &str = "An office in a fine, well-known street \u{2013} five floors,  waffles at the official \
                       buffet; responsibilities ask for 12,500.75 of effort.";

/// `Т` after a space is kerned with it in Roboto, and `То` are kerned with each other.
const RUSSIAN: &str = "Заказ №12 доставлен, Тамара. Получить его можно «сегодня» — до 20:00, \
                       а также завтра.";

/// The widths a text is broken at: from less than a word of it to all of it on one line.
fn widths() -> impl Iterator<Item = f32> {
    (0_u16..44).map(|step| 24.0 + 17.3 * f32::from(step))
}

fn at<'s>(ask: Ask, width: f32, spec: ParagraphSpec<'s>) -> ParagraphSpec<'s> {
    ask(spec.max_width(width))
}

fn parleys(page: &Page, text: &str, width: f32) -> ParagraphLayout {
    let spans = [(SharedText::from(text), page.style.clone())];
    let spec = at(
        page.ask,
        width,
        ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr),
    );
    TextContext::new(page.context.fonts())
        .relayout(&spec, None, Purpose::Measure)
        .expect("the fixture lays out")
}

/// Holds `text` against Parley's at each of [`widths`]: set there, and moved there from the width
/// before. At how many its style gave all but its letters, and at how many it moved without a shaping.
fn compare(page: &mut Page, text: &str) -> (usize, usize) {
    let (mut set, mut moved) = (0, 0);
    let mut held: Option<ParagraphLayout> = None;
    for width in widths() {
        let parley = answers(&parleys(page, text, width));
        let spans = [(SharedText::from(text), page.style.clone())];
        let spec = at(
            page.ask,
            width,
            ParagraphSpec::new(&spans, 16.0, TextDirection::Ltr),
        );
        let before = page.context.prepared.set;
        let layout = page
            .context
            .relayout(&spec, None, Purpose::Commit)
            .expect("the fixture lays out");
        if page.context.prepared.set > before {
            set += 1;
        }
        assert_eq!(answers(&layout), parley, "{text:?} set {width} wide");
        if let Some(held) = &mut held
            && held.move_to_box(spec.min_width, spec.max_width, spec.max_height) != Moved::Unknown
        {
            held.place_read_lines();
            moved += 1;
            assert_eq!(answers(held), parley, "{text:?} moved to be {width} wide");
        }
        // Before anything is kept of it, a text is shaped for each box.
        page.context.shape_cache.drop_kept();
        held = Some(held.unwrap_or(layout));
    }
    (set, moved)
}

#[test]
fn a_paragraph_in_a_known_style_answers_as_parleys_does() {
    let styles = [
        ("plain", roboto()),
        (
            "small and high",
            roboto().with_font_size(11.3).with_height(1.57),
        ),
        ("spaced", roboto().with_letter_spacing(0.5)),
        ("bold", roboto().with_font_weight(FontWeight::BOLD)),
    ];
    let asks: [(&str, Ask); 6] = [
        ("at the left", |spec| spec),
        ("in the middle", |spec| {
            spec.min_width(300.0).text_align(TextAlign::Center)
        }),
        ("at the right", |spec| spec.text_align(TextAlign::End)),
        ("of two lines at most", |spec| spec.max_lines(2)),
        ("balanced", |spec| spec.wrap(TextWrap::Balance)),
        ("of a high line", |spec| spec.line_height(31.7)),
    ];
    for (name, style) in styles {
        for (place, ask) in asks {
            let mut page = Page::new(style.clone(), ask);
            page.teach(["Name", "Known"]);
            page.teach(["Имя", "Дом"]);
            for text in [ENGLISH, RUSSIAN] {
                let (set, moved) = compare(&mut page, text);
                eprintln!("{name} {place}: {set}, {moved} of {}", widths().count());
                assert!(
                    set > 9 && moved > 20,
                    "{name} {place}: {set}, {moved} of {text:?}"
                );
            }
        }
    }
}
