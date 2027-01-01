//! A paragraph of several lines in a known style against the same one set by Parley.

use super::{Ask, Page, answers, roboto};
use crate::parley_text::line_ends::ROUNDED;
use crate::parley_text::shape::{ParagraphLayout, ParagraphSpec, Purpose, RewidthOutcome};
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

/// Capitals Roboto kerns with a space: one between two `T` is kerned with both, and there more than one
/// of them is shaped again with a letter of the word before it. Two spaces start the text.
const KERNED: &str = "  To Y. T. Yes, AT THE LOT TO A HAT THAT IT TURNS. T T T, BUT TEN.";

/// The widths a text is broken at: from less than a word of it to all of it on one line.
fn widths() -> impl Iterator<Item = f32> {
    (0_u16..44).map(|step| 24.0 + 17.3 * f32::from(step))
}

fn at(ask: Ask, width: f32, spec: ParagraphSpec<'_>) -> ParagraphSpec<'_> {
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

/// Holds `one` to answer what `parley` does, and names the answers it does not.
fn assert_same(one: &str, parley: &str, case: &str) {
    let unlike = one
        .lines()
        .zip(parley.lines())
        .filter(|(one, parley)| one != parley);
    let unlike = unlike
        .take(3)
        .map(|(one, parley)| format!("{one}\n  Parley's {parley}\n"));
    assert!(one == parley, "{case}:\n{}", unlike.collect::<String>());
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
        assert_same(
            &answers(&layout),
            &parley,
            &format!("{text:?} set {width} wide"),
        );
        // What it says it hangs by at most, which is added up in another order.
        let hangs = layout.label_rows().map(|row| row.hang);
        assert!(
            layout.hang() >= hangs.fold(0.0, f32::max) * (1.0 - ROUNDED),
            "{text:?} {width} wide"
        );
        if let Some(held) = &mut held
            && held.move_to_box(spec.min_width, spec.max_width, spec.max_height)
                != RewidthOutcome::Unknown
        {
            held.place_read_lines();
            moved += 1;
            assert_same(
                &answers(held),
                &parley,
                &format!("{text:?} moved to be {width} wide"),
            );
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
        // Each rule is held in one style, and where a line starts in each.
        let asks = if name == "plain" {
            &asks[..]
        } else {
            &asks[..2]
        };
        for (place, ask) in asks {
            let mut page = Page::new(style.clone(), *ask);
            page.teach(["Name", "Known"]);
            page.teach(["Имя", "Дом"]);
            for (text, by_its_style) in [(ENGLISH, 39), (RUSSIAN, 40), (KERNED, 37)] {
                let (set, moved) = compare(&mut page, text);
                if (name, *place) == ("plain", "at the left") {
                    // All but those a word is wider than, and for the last one those that end a line where
                    // the next one shapes its space again.
                    assert_eq!(set, by_its_style, "{text:?}");
                }
                // A ligature that synthetic bold sets wider is Parley's.
                let is_parleys = name == "bold" && text == ENGLISH;
                // A word is wider than a few of the boxes.
                assert!(
                    moved > 34 && if is_parleys { set == 0 } else { set > 20 },
                    "{name} {place}: {set}, {moved} of {text:?}"
                );
            }
        }
    }
}

/// A paragraph the context keeps is moved to a new width, and its letters are shaped alone for another
/// alignment: neither is Parley's.
#[test]
fn a_kept_paragraph_in_a_known_style_is_not_parleys_again() {
    let mut page = Page::new(roboto(), |spec| spec.max_width(300.0));
    page.teach(["Name", "Known"]);
    // Kept from the second time on.
    assert!(page.set(ENGLISH).1 && page.set(ENGLISH).1, "premise");
    let shaped = page.context.shaped;
    page.ask = |spec| spec.max_width(200.0);
    assert!(!page.set(ENGLISH).1);
    assert_eq!(page.context.shaped, shaped, "moved");
    page.ask = |spec| spec.max_width(200.0).text_align(TextAlign::End);
    assert!(page.set(ENGLISH).1, "aligned");
}

/// A style whose texts all take several lines is learnt from them.
#[test]
fn a_paragraph_teaches_its_style() {
    let mut page = Page::new(roboto(), |spec| spec.max_width(300.0));
    page.teach([
        ENGLISH,
        "Another text that is long enough to take two lines.",
    ]);
    assert!(page.check("And the third one of them, which its style sets on two lines."));
    assert!(page.check("Short"));
}

/// A size whose line box Parley rounds stands each line, however far down, where Parley has it.
#[test]
fn the_lines_of_any_size_stand_where_parleys_do() {
    for step in 0_u16..40 {
        let size = 9.0 + 0.37 * f64::from(step);
        let mut page = Page::new(roboto().with_font_size(size), |spec| spec.max_width(150.0));
        page.teach(["Name", "Known"]);
        assert!(
            page.check("A text that takes a few lines of its box"),
            "{size}"
        );
    }
}
