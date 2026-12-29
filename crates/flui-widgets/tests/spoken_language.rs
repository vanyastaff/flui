//! The language a screen reader speaks each word in (ADR-0590), read back through
//! `accesskit_consumer` as an adapter reads it: a node that states none is spoken in the one of
//! the nearest node above that does.
//!
//! The tests stay on the widget harness: `flui_testing::scenario::Tester` reads no language of a
//! node (the `A11yQuery` entry of ADR-0400 in `docs/gaps.md`).

use accesskit::Role;
use flui_foundation::geometry::EdgeInsets;
use flui_painting::typography::{TextLanguage, TextOverflow, TextSpan, TextStyle};
use flui_platform::Locale;
use flui_semantics::SemanticsRole;
use flui_view::BoxedView;
use flui_view::prelude::*;
use flui_widgets::{
    BoxedLocalizationsDelegate, Column, GlobalWidgetsLocalizationsDelegate, ListView,
    Localizations, MergeSemantics, Padding, SelectionArea, Semantics, SizedBox, Text,
};

use crate::common::{LaidOut, lay_out, loose};

fn language(tag: &str) -> TextLanguage {
    tag.parse::<TextLanguage>().expect("a well-formed tag")
}

/// `child` under the resources of `locale`.
fn localized(locale: &str, child: impl IntoView) -> Localizations {
    Localizations::new(
        Locale::try_new(locale, None::<&str>).expect("a valid locale"),
        vec![BoxedLocalizationsDelegate::new(
            GlobalWidgetsLocalizationsDelegate,
        )],
        child,
    )
}

/// A span of `text` in the language of `tag`.
fn phrase(text: &str, tag: &str) -> TextSpan {
    TextSpan::styled(text, TextStyle::new().with_language(language(tag)))
}

/// `parts` as one text, each a span, with a language where one is named.
fn text(parts: &[(&str, Option<&str>)]) -> Text {
    let spans = parts.iter().map(|&(part, tag)| match tag {
        Some(tag) => phrase(part, tag),
        None => TextSpan::new(part),
    });
    Text::rich(spans.fold(TextSpan::default(), TextSpan::with_child))
}

/// What a reader says for each node that says anything, with the language it says it in. The two
/// nodes for announcements say nothing here.
fn spoken(laid: &LaidOut) -> Vec<(String, String)> {
    let update = laid.a11y_tree().expect("semantics enabled").raw().clone();
    let tree = accesskit_consumer::Tree::new(update, true);
    let mut said = Vec::new();
    let mut left = vec![tree.state().root()];
    while let Some(node) = left.pop() {
        let words = node.data().label().or_else(|| node.data().value());
        if let Some(words) = words.filter(|words| !words.is_empty() && node.role() != Role::TextRun)
        {
            let language = node.language().unwrap_or("-");
            said.push((words.to_owned(), language.to_owned()));
        }
        left.extend(node.children().rev());
    }
    said
}

fn mounted(root: impl View) -> LaidOut {
    let mut laid = lay_out(root, loose(600.0));
    laid.enable_semantics();
    laid.pump();
    laid
}

/// [`spoken`] in pairs a table can hold.
#[track_caller]
fn assert_spoken(laid: &LaidOut, expected: &[(&str, &str)], case: &str) {
    let said = spoken(laid);
    let said: Vec<_> = said.iter().map(|(a, b)| (a.as_str(), b.as_str())).collect();
    assert_eq!(said, expected, "{case}");
}

/// Texts are spoken in the application's language, one that names its own in that, and a phrase
/// apart from the words around it, with the signs beside it. A button is still one name.
#[test]
fn each_word_is_spoken_in_its_language() {
    let fr = Some("fr");
    let mixed = || text(&[("Слово ", None), ("café", fr), (". Ещё", None)]);
    let button = |child: BoxedView| {
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .child(child)
    };
    let page = Column::new((
        Text::new("Привет"),
        Text::new("Bonjour").style(TextStyle::new().with_language(language("fr"))),
        text(&[("À ", fr), ("bientôt", fr)]),
        text(&[("Это ", None), ("тоже", Some("ru"))]),
        mixed(),
        text(&[("Мой ", None), ("chat", fr), ("!", None)]),
        button(mixed().boxed()),
        button(text(&[("Ouvrir", fr)]).boxed()),
        MergeSemantics::new().child(Column::new((Text::new("Имя"), text(&[("Zoé", fr)])))),
        localized("de", Column::new((Text::new("Hallo"), Text::new("Welt")))),
        Text::new("Снова"),
    ));
    let laid = mounted(localized("ru", page));
    let expected = [
        ("Привет", "ru"),
        ("Bonjour", "fr"),
        ("À bientôt", "fr"),
        ("Это тоже", "ru"),
        ("Слово ", "ru"),
        ("café", "fr"),
        (". Ещё", "ru"),
        ("Мой ", "ru"),
        ("chat!", "fr"),
        ("Слово café. Ещё", "ru"),
        ("Ouvrir", "fr"),
        ("Имя Zoé", "ru"),
        ("Hallo", "de"),
        ("Welt", "de"),
        ("Снова", "ru"),
    ];
    assert_spoken(&laid, &expected, "in Russian");
}

/// Selectable, a text is read the same, and what is typed as one of its parts holds its runs.
#[test]
fn a_selectable_text_is_spoken_in_its_languages() {
    let page = SelectionArea::new(text(&[("Слово ", None), ("café", Some("fr"))]));
    let laid = mounted(localized("ru", page));
    assert_spoken(&laid, &[("Слово ", "ru"), ("café", "fr")], "selectable");

    let update = laid.a11y_tree().expect("semantics enabled").raw().clone();
    let tree = accesskit_consumer::Tree::new(update, true);
    let mut runs = Vec::new();
    let mut left = vec![tree.state().root()];
    while let Some(node) = left.pop() {
        if node.role() == Role::TextRun {
            let text = node.data().value().expect("a run has its text").to_owned();
            runs.push((text, node.language().map(str::to_owned)));
        }
        left.extend(node.children().rev());
    }
    let run = |text: &str, language: &str| (text.to_owned(), Some(language.to_owned()));
    assert_eq!(runs, [run("Слово ", "ru"), run("café", "fr")]);
}

/// A link is one stop: a phrase inside it takes no part of it away.
#[test]
fn a_link_with_a_phrase_in_it_stays_one_link() {
    let link = TextSpan::new("Меню ")
        .with_link("app://menu")
        .with_child(phrase("à la carte", "fr"));
    let content = TextSpan::new("Смотри ").with_child(link);
    let page = Text::rich(content).on_link(|_ctx, _link| {});
    let laid = mounted(localized("ru", page));
    let expected = [("Смотри ", "ru"), ("Меню à la carte", "ru")];
    assert_spoken(&laid, &expected, "a link");
}

/// Words an ellipsis stands for are read, as they are of a text in one language.
#[test]
fn a_text_cut_short_is_spoken_whole() {
    let long = text(&[("Слово и слово и ", None), ("café crème", Some("fr"))])
        .max_lines(1)
        .overflow(TextOverflow::Ellipsis);
    let laid = mounted(localized("ru", SizedBox::new(60.0, 40.0).child(long)));
    let expected = [("Слово и слово и ", "ru"), ("café crème", "fr")];
    assert_spoken(&laid, &expected, "cut short");
}

/// Another locale, and another language for a phrase, are told with no change of a word.
#[test]
fn a_change_of_language_is_told() {
    let page =
        |locale: &str, tag: &str| localized(locale, text(&[("Menu ", None), ("Ada", Some(tag))]));
    let mut laid = mounted(page("en", "fr"));
    let steps = [
        ("en", "de", vec![("Menu ", "en"), ("Ada", "de")]),
        ("nl", "de", vec![("Menu ", "nl"), ("Ada", "de")]),
        ("de", "de", vec![("Menu Ada", "de")]),
        ("en", "de", vec![("Menu ", "en"), ("Ada", "de")]),
    ];
    for (locale, tag, expected) in steps {
        laid.pump_widget(page(locale, tag));
        assert_spoken(&laid, &expected, &format!("{tag} in {locale}"));
    }
}

/// Signs in the style of a phrase lend their language to no word beside them.
#[test]
fn signs_in_a_language_give_it_to_no_word() {
    let stars = || Text::new("★★★").style(TextStyle::new().with_language(language("fr")));
    let page = Column::new((
        MergeSemantics::new().child(Column::new((stars(), Text::new("Отзыв")))),
        MergeSemantics::new().child(Column::new((Text::new("Отзыв"), stars()))),
        text(&[("«", None), ("Merci", Some("fr")), ("»", None)]),
    ));
    let laid = mounted(localized("ru", page));
    let expected = [("★★★ Отзыв", "ru"), ("Отзыв ★★★", "ru"), ("«Merci»", "fr")];
    assert_spoken(&laid, &expected, "signs");
}

/// What an author says of a part of the page holds for the controls in it and for nothing beside
/// it, and a text that names its language keeps it there though the application is in it too.
#[test]
fn an_authors_language_holds_for_what_is_beneath() {
    let button = |name: &str| {
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Button)
            .label(name)
            .child(SizedBox::new(20.0, 20.0))
    };
    let french = Semantics::new().language("fr").child(Column::new((
        button("Ouvrir"),
        button("Fermer"),
        text(&[("Привет", Some("ru"))]),
        text(&[("Salut, ", None), ("Welt", Some("de"))]),
        Semantics::new()
            .container(true)
            .role(SemanticsRole::Heading)
            .language("en-US")
            .child(text(&[("News", Some("en"))])),
    )));
    let page = Semantics::new()
        .container(true)
        .child(Column::new((button("Купить"), french)));
    let laid = mounted(localized("ru", page));
    let mut said = spoken(&laid);
    said.sort();
    let mut expected = [
        ("Купить", "ru"),
        ("Ouvrir", "fr"),
        ("Fermer", "fr"),
        ("Salut, ", "fr"),
        ("Welt", "de"),
        ("News", "en-US"),
        ("Привет", "ru"),
    ]
    .map(|(words, language)| (words.to_owned(), language.to_owned()));
    expected.sort();
    assert_eq!(said, expected);
}

/// A link that runs nothing is read as the text it is in, and one that does names its language.
#[test]
fn a_link_is_apart_only_where_it_leads_somewhere() {
    let content = || {
        let link = phrase("café", "fr").with_link("app://cafe");
        TextSpan::new("Слово и ")
            .with_child(TextSpan::new("меню ").with_link("app://menu"))
            .with_child(link)
            .with_child(TextSpan::new("."))
    };
    let laid = mounted(localized("ru", Text::rich(content())));
    let expected = [("Слово и меню ", "ru"), ("café.", "fr")];
    assert_spoken(&laid, &expected, "a link to nowhere");

    let routed = Text::rich(content()).on_link(|_ctx, _link| {});
    let laid = mounted(localized("ru", routed));
    let expected = [
        ("Слово и ", "ru"),
        ("меню ", "ru"),
        ("café", "fr"),
        (".", "ru"),
    ];
    assert_spoken(&laid, &expected, "a link");
}

/// Words that `max_lines` leaves out with nothing in their place are read, selectable or not.
#[test]
fn words_on_a_line_left_out_are_spoken() {
    let long = || {
        text(&[("Слово и слово ", None), ("café crème", Some("fr"))])
            .max_lines(1)
            .overflow(TextOverflow::Clip)
    };
    let expected = [("Слово и слово ", "ru"), ("café crème", "fr")];
    let boxed = |child: BoxedView| localized("ru", SizedBox::new(60.0, 40.0).child(child));
    assert_spoken(&mounted(boxed(long().boxed())), &expected, "plain");
    let selectable = SelectionArea::new(long()).boxed();
    assert_spoken(&mounted(boxed(selectable)), &expected, "selectable");
}

/// A row of a list that is a text in several languages has its place in the list on the first part.
#[test]
fn a_row_in_several_languages_keeps_its_place() {
    let row = |index: usize| {
        let row = text(&[("Слово ", None), ("café", Some("fr"))]);
        if index == 0 {
            row.boxed()
        } else {
            Padding::new(EdgeInsets::all(1.0)).child(row).boxed()
        }
    };
    let list = ListView::new(40.0, vec![row(0), row(1)]);
    let laid = mounted(localized("ru", SizedBox::new(300.0, 300.0).child(list)));
    let update = laid.a11y_tree().expect("semantics enabled").raw().clone();
    let places: Vec<_> = (update.nodes.iter())
        .filter_map(|(_, node)| Some((node.label()?.to_owned(), node.position_in_set()?)))
        .collect();
    assert_eq!(places, [("Слово ".to_owned(), 0), ("Слово ".to_owned(), 1)]);
}

/// Text behind a link that `max_lines` leaves out is left out whole, in whatever languages it is.
#[test]
fn a_phrase_after_words_left_out_is_left_out() {
    let content = TextSpan::default()
        .with_child(TextSpan::new("Меню\n").with_link("app://menu"))
        .with_child(TextSpan::new("Слово "))
        .with_child(phrase("café", "fr"));
    let page = Text::rich(content)
        .max_lines(1)
        .overflow(TextOverflow::Clip)
        .on_link(|_ctx, _link| {});
    let laid = mounted(localized("ru", page));
    assert_spoken(&laid, &[("Меню\n", "ru")], "after a link");
}

/// Selectable, a link to nowhere with a reading of its own is a part, and the words around it are.
#[test]
fn a_selectable_link_to_nowhere_keeps_its_reading() {
    let content = TextSpan::new("См. ")
        .with_child(
            TextSpan::new("п. 1")
                .with_link("app://one")
                .with_semantics_label("пункт первый"),
        )
        .with_child(TextSpan::new(" и "))
        .with_child(phrase("café", "fr"));
    let laid = mounted(localized("ru", SelectionArea::new(Text::rich(content))));
    let expected = [
        ("См. ", "ru"),
        ("пункт первый", "ru"),
        (" и ", "ru"),
        ("café", "fr"),
    ];
    assert_spoken(&laid, &expected, "selectable");
}
