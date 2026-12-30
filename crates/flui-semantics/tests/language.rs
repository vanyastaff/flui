//! The language of a node that is formed of several (ADR-0590 §1).

use flui_semantics::SemanticsConfiguration;

/// A text that reads `label`, whose words are in `language` where it differs from the one around.
fn words(label: &str, language: Option<&str>) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    config.set_label(label);
    if let Some(language) = language {
        config.set_words_language(language);
    }
    config
}

/// A node with a language its author gave it, and a `label` where that is not empty.
fn authored(label: &str, language: &str) -> SemanticsConfiguration {
    let mut config = SemanticsConfiguration::new();
    if !label.is_empty() {
        config.set_label(label);
    }
    config.set_language(language);
    config
}

/// The language of a node that takes `parts` in turn, by an ordinary merge and by a forced one.
fn merged(mut node: SemanticsConfiguration, parts: &[SemanticsConfiguration]) -> Option<String> {
    let mut forced = node.clone();
    let mut merge = forced.forced_merge(parts.iter());
    for part in parts {
        merge.absorb(part);
        node.absorb(part);
    }
    merge.finish();
    assert_eq!(node.language(), forced.language(), "the two merges agree");
    node.language().map(str::to_owned)
}

/// Words lend a node their language only where all of its words are in it, in whatever order they
/// come: none of a phrase's neighbours is read in the phrase's language.
#[test]
fn a_node_has_the_language_all_its_words_are_in() {
    let none = SemanticsConfiguration::new;
    let (fr, de) = (Some("fr"), Some("de"));
    let cases = [
        ("one", vec![words("Bonjour", fr)], fr),
        (
            "two alike",
            vec![words("Bonjour", fr), words("Ada", fr)],
            fr,
        ),
        (
            "two alike but for the case of the tag",
            vec![words("Bonjour", Some("fr-FR")), words("Ada", Some("fr-fr"))],
            Some("fr-FR"),
        ),
        ("two", vec![words("Bonjour", fr), words("Hallo", de)], None),
        (
            "before the page's",
            vec![words("Bonjour", fr), words("Hi", None)],
            None,
        ),
        (
            "after the page's",
            vec![words("Hi", None), words("Bonjour", fr)],
            None,
        ),
        (
            "a third that agrees with the first",
            vec![words("Bonjour", fr), words("Hallo", de), words("Salut", fr)],
            None,
        ),
        (
            "signs beside them",
            vec![words("•", None), words("Bonjour", fr), words("!", None)],
            fr,
        ),
        (
            "signs in a language beside words",
            vec![words("★", fr), words("Hi", None), words("•", fr)],
            None,
        ),
        (
            "signs in a language beside words in another",
            vec![words("★", fr), words("Hallo", de)],
            de,
        ),
        ("signs in a language alone", vec![words("★", fr)], None),
        (
            "words whose author names their language",
            vec![authored("Bonjour", "fr"), words("Hi", None)],
            None,
        ),
        (
            "a language with no words of its own",
            vec![authored("", "fr"), words("Ada", None)],
            None,
        ),
    ];
    for (case, parts, language) in cases {
        assert_eq!(merged(none(), &parts).as_deref(), language, "{case}");
    }
}

/// What an author says of a whole node holds for all that is merged into it.
#[test]
fn an_authors_language_holds_for_all_a_node_takes() {
    let parts = [words("Hallo", Some("de")), words("Ada", None)];
    assert_eq!(merged(authored("", "fr"), &parts).as_deref(), Some("fr"));
    assert_eq!(
        merged(authored("Bonjour", "fr"), &parts).as_deref(),
        Some("fr")
    );
}

/// An annotation around a control gives it its language with its name, unless the control says
/// words in another.
#[test]
fn an_annotation_gives_the_control_it_names_its_language() {
    let (fr, de) = (Some("fr"), Some("de"));
    let quiet = SemanticsConfiguration::new;
    let cases = [
        (
            "a name for a quiet control",
            quiet(),
            authored("Ouvrir", "fr"),
            fr,
        ),
        (
            "a name for its words",
            words("Menu", None),
            authored("Ouvrir", "fr"),
            fr,
        ),
        ("no name", words("Ouvrir", None), authored("", "fr"), fr),
        (
            "no name, other words",
            words("Hallo", de),
            authored("", "fr"),
            de,
        ),
        (
            "a name, other words",
            words("Hallo", de),
            authored("Ouvrir", "fr"),
            None,
        ),
        (
            "a name in the page's",
            words("Hallo", de),
            words("Open", None),
            None,
        ),
        (
            "a phrase for a name",
            words("Menu", None),
            words("Ouvrir", fr),
            None,
        ),
        ("none", words("Menu", None), words("Open", None), None),
        (
            "the control's author",
            authored("Hallo", "de"),
            authored("Ouvrir", "fr"),
            de,
        ),
    ];
    for (case, mut control, annotation, language) in cases {
        control.absorb_enclosing(&annotation);
        assert_eq!(control.language(), language, "{case}");
    }
}

/// A node whose label goes to the nodes beneath keeps no language of the words that went.
#[test]
fn a_node_without_its_label_has_no_language_of_words() {
    let mut node = words("Bonjour", Some("fr"));
    node.clear_label();
    assert_eq!((node.label(), node.language()), (None, None));

    let mut node = authored("Bonjour", "fr");
    node.clear_label();
    assert_eq!((node.label(), node.language()), (None, Some("fr")));
}

/// Words in another language than their node's author gave it stay out of it, unless they name a
/// control, whose name is one.
#[test]
fn words_in_another_language_stay_out_of_an_authors() {
    let (french, page) = (authored("", "fr"), words("Menu", None));
    let cases = [
        ("another", &french, words("Hallo", Some("de")), false),
        ("the same", &french, words("Salut", Some("FR")), true),
        ("one of no language", &french, words("Ada", None), true),
        ("signs", &french, words("•", Some("de")), true),
        ("into a phrase", &page, words("Hallo", Some("de")), true),
    ];
    for (case, node, beneath, taken) in cases {
        assert_eq!(node.can_absorb(&beneath, false), taken, "{case}");
        assert!(node.can_absorb(&beneath, true), "{case}, in a control");
    }
}

/// A value, a tooltip and a placeholder that the node has already stay its own, and so does their
/// language: what a merge leaves behind says nothing for the node.
#[test]
fn words_a_merge_leaves_behind_lend_no_language() {
    type Set = fn(&mut SemanticsConfiguration, &str);
    let sets: [(&str, Set); 3] = [
        ("value", |config, text| config.set_value(text)),
        ("tooltip", |config, text| config.set_tooltip(text)),
        ("placeholder", |config, text| config.set_placeholder(text)),
    ];
    for (name, set) in sets {
        let of = |text: &str, language: &str| {
            let mut config = SemanticsConfiguration::new();
            set(&mut config, text);
            config.set_words_language(language);
            config
        };
        let taken = [of("Bonjour", "fr"), of("Hallo", "de")];
        assert_eq!(
            merged(SemanticsConfiguration::new(), &taken).as_deref(),
            Some("fr"),
            "{name}"
        );
    }
}
