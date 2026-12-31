//! The checks of a catalog's files (ADR-0550 §1 to §3, §7), one row for each
//! rule, over files written for the test. The compile-fail suite
//! `crates/flui-widgets/tests/message_catalog_ui/` holds the same rules
//! through the macros.

use std::path::PathBuf;

use super::build::{self, ReadFile, Shape};
use super::profile::Kind;

fn file(tag: &str, text: &str) -> ReadFile {
    ReadFile {
        path: PathBuf::from(format!("l10n/{tag}.toml")),
        shown: format!("l10n/{tag}.toml"),
        bytes: text.as_bytes().to_vec(),
    }
}

/// A case: its rule, its files by tag, and the words its error holds.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

const EN: &str = "[messages]\nback = 'Back'\nrows = '''\n.input {$count :integer}\n.match $count\none {{{$count} row}}\n* {{{$count} rows}}'''\n";

/// Each refusal: the files, and the words its error holds.
#[test]
fn each_rule_refuses_with_file_key_and_locale() {
    let refused: &[Case] = &[
        (
            "file name not a tag",
            &[("en", EN), ("de_AT", "[messages]\nback = 'x'")],
            &["de_AT", "not a tag"],
        ),
        (
            "deprecated language",
            &[("en", EN), ("iw", "[messages]\nback = 'x'")],
            &["`iw`", "write `he`"],
        ),
        (
            "deprecated region",
            &[("en", EN), ("de-DD", "[messages]\nback = 'x'")],
            &["`DD`", "write `DE`"],
        ),
        (
            "key not an identifier",
            &[("en", "[messages]\nBack = 'x'")],
            &["`Back`", "[a-z][a-z0-9_]*"],
        ),
        (
            "key a keyword",
            &[("en", "[messages]\ntype = 'x'")],
            &["`type`", "keyword"],
        ),
        (
            "variable a keyword",
            &[("en", "[messages]\nm = '.input {$type :integer} {{x}}'")],
            &["`$type`", "keyword"],
        ),
        (
            "integer literal",
            &[("en", "[messages]\nm = '{|5| :integer}'")],
            &["literal `5`"],
        ),
        (
            "integer literal of a local",
            &[(
                "en",
                "[messages]\nm = '.local $n = {|1| :integer} {{{$n}}}'",
            )],
            &["literal `1` in a `.local`"],
        ),
        (
            "markup",
            &[("en", "[messages]\nm = '{#b}x{/b}'")],
            &["markup"],
        ),
        (
            "u option",
            &[("en", "[messages]\nm = '{$x :string u:dir=rtl}'")],
            &["`u:dir`"],
        ),
        (
            "option outside the profile",
            &[("en", "[messages]\nm = '{$x :integer signDisplay=always}'")],
            &["`signDisplay`"],
        ),
        (
            "function outside the profile",
            &[("en", "[messages]\nm = '{$x :number}'")],
            &["`:number`"],
        ),
        (
            "string selector",
            &[(
                "en",
                "[messages]\nm = '.input {$x :string} .match $x a {{a}} * {{b}}'",
            )],
            &["over a string"],
        ),
        (
            "key neither category nor integer",
            &[(
                "en",
                "[messages]\nm = '.input {$x :integer} .match $x foo {{a}} * {{b}}'",
            )],
            &["`foo`", "neither"],
        ),
        (
            "too many selectors",
            &[(
                "en",
                "[messages]\nm = '.input {$a :integer} .input {$b :integer} .input {$c :integer} .input {$d :integer} .input {$e :integer} .match $a $b $c $d $e * * * * * {{x}}'",
            )],
            &["5 selectors", "bound is 4"],
        ),
        (
            "too many arguments",
            &[(
                "en",
                "[messages]\nm = '.input {$a} .input {$b} .input {$c} .input {$d} .input {$e} .input {$f} .input {$g} .input {$h} .input {$i} {{x}}'",
            )],
            &["9 arguments", "bound is 8"],
        ),
        (
            "syntax error",
            &[("en", "[messages]\nm = 'a } b'")],
            &["syntax error"],
        ),
        (
            "data model error",
            &[(
                "en",
                "[messages]\nm = '.input {$x :integer} .match $x one {{a}}'",
            )],
            &["missing-fallback-variant"],
        ),
        (
            "directory without its source",
            &[("de", "[messages]\nback = 'x'")],
            &["no file `en.toml`"],
        ),
        (
            "arguments without declarations",
            &[(
                "en",
                "[messages]\nm = 'Tab {$index :integer} of {$count :integer}'",
            )],
            &["not declared with `.input`"],
        ),
        (
            "missing message",
            &[
                ("en", EN),
                ("de-AT", "inherits = 'de'\n[messages]\nback = 'x'"),
                ("de", "[messages]\nback = 'y'"),
            ],
            &["de-AT.toml", "`rows`", "missing"],
        ),
        (
            "missing message without inherits",
            &[("en", EN), ("de", "[messages]\nback = 'x'")],
            &["`de`", "`rows`", "without `inherits`"],
        ),
        (
            "extra message",
            &[
                ("en", EN),
                (
                    "de",
                    "pending = ['rows']\n[messages]\nback = 'x'\nfront = 'y'",
                ),
            ],
            &["`front`", "no such message"],
        ),
        (
            "inherits no file",
            &[
                ("en", EN),
                ("de-AT", "inherits = 'de'\n[messages]\nback = 'x'"),
            ],
            &["names no file"],
        ),
        (
            "inherits another language",
            &[
                ("en", EN),
                ("fr", "pending = ['rows']\n[messages]\nback = 'x'"),
                ("de", "inherits = 'fr'\n[messages]\nback = 'x'"),
            ],
            &["another language"],
        ),
        (
            "inherits cycle",
            &[
                ("en", EN),
                ("de", "inherits = 'de-AT'\n[messages]\nback = 'x'"),
                ("de-AT", "inherits = 'de'\n[messages]\nback = 'y'"),
            ],
            &["leads back"],
        ),
        (
            "inherits in the source",
            &[("en", "inherits = 'en-GB'\n[messages]\nback = 'x'")],
            &["source file inherits from nothing"],
        ),
        (
            "undeclared argument",
            &[
                ("en", EN),
                (
                    "de",
                    "[messages]\nback = 'x'\nrows = '''\n.input {$n :integer}\n.match $n\none {{eine}}\n* {{viele}}'''",
                ),
            ],
            &["`$n`", "no variable the source"],
        ),
        (
            "retyped argument",
            &[
                ("en", EN),
                (
                    "de",
                    "[messages]\nback = 'x'\nrows = '{$count :string} Zeilen'",
                ),
            ],
            &["`$count`", "as a string"],
        ),
        (
            "pending and translated",
            &[
                ("en", EN),
                ("de", "pending = ['back', 'rows']\n[messages]\nback = 'x'"),
            ],
            &["`back`", "translates"],
        ),
        (
            "pending unknown message",
            &[
                ("en", EN),
                ("de", "pending = ['front', 'rows']\n[messages]\nback = 'x'"),
            ],
            &["`front`", "does not have"],
        ),
        (
            "pending in the source",
            &[("en", "pending = ['back']\n[messages]\nback = 'x'")],
            &["lists nothing under `pending`"],
        ),
        (
            "uncovered plural category",
            &[
                ("en", EN),
                (
                    "ru",
                    "[messages]\nback = 'x'\nrows = '''\n.input {$count :integer}\n.match $count\none {{a}}\nfew {{b}}\n* {{c}}'''",
                ),
            ],
            &["`many`", "`ru`"],
        ),
        (
            "unselected plural category",
            &[(
                "en",
                "[messages]\nrows = '''\n.input {$count :integer}\n.match $count\none {{a}}\nfew {{b}}\n* {{c}}'''",
            )],
            &["`few`", "never selects"],
        ),
        (
            "exact key covers no category",
            &[(
                "en",
                "[messages]\nrows = '''\n.input {$count :integer}\n.match $count\n1 {{a}}\n* {{c}}'''",
            )],
            &["`one`", "has no key"],
        ),
        (
            "exact selector with a category",
            &[(
                "en",
                "[messages]\nrows = '''\n.input {$count :integer select=exact}\n.match $count\none {{a}}\n* {{c}}'''",
            )],
            &["`one`", "select=exact"],
        ),
        (
            "uncovered plural category of a script tag",
            &[
                ("en", EN),
                (
                    "sr-Latn",
                    "[messages]\nback = 'x'\nrows = '''\n.input {$count :integer}\n.match $count\none {{a}}\n* {{c}}'''",
                ),
            ],
            &["`few`", "rules of `sr`"],
        ),
    ];
    for (rule, files, words) in refused {
        let read: Vec<ReadFile> = files.iter().map(|(tag, text)| file(tag, text)).collect();
        match build::catalog("Fixture", &read, "en") {
            Ok(_) => panic!("{rule}: compiled"),
            Err(error) => {
                for word in *words {
                    assert!(error.contains(word), "{rule}: `{error}` lacks {word}");
                }
            }
        }
    }
}

#[test]
fn a_complete_catalog_compiles() {
    let accepted: &[(&str, &[(&str, &str)])] = &[
        (
            "inherited messages are complete",
            &[
                ("en", EN),
                ("de", "pending = ['rows']\n[messages]\nback = 'Zurück'"),
                ("de-AT", "inherits = 'de'\n[messages]\nback = 'Retour'"),
            ],
        ),
        (
            "other named beside the wildcard",
            &[
                ("en", EN),
                (
                    "ru",
                    "[messages]\nback = 'x'\nrows = '''\n.input {$count :integer}\n.match $count\none {{a}}\nfew {{b}}\nmany {{c}}\nother {{d}}\n* {{e}}'''",
                ),
            ],
        ),
        (
            "categories covered by selector",
            &[
                (
                    "en",
                    "[messages]\nm = '''\n.input {$a :integer}\n.input {$b :integer}\n.match $a $b\none * {{1}}\n* one {{2}}\n* * {{3}}'''",
                ),
                (
                    "ru",
                    "[messages]\nm = '''\n.input {$a :integer}\n.input {$b :integer}\n.match $a $b\none * {{1}}\nfew * {{2}}\nmany * {{3}}\n* one {{4}}\n* few {{5}}\n* many {{6}}\n* * {{7}}'''",
                ),
            ],
        ),
    ];
    for (rule, files) in accepted {
        let read: Vec<ReadFile> = files.iter().map(|(tag, text)| file(tag, text)).collect();
        if let Err(error) = build::catalog("Fixture", &read, "en") {
            panic!("{rule}: {error}");
        }
    }
}

/// The parameters are the declarations in their order, not the words'.
#[test]
fn a_reworded_pattern_keeps_its_parameters() {
    let read = [file(
        "en",
        "[messages]\nmoved_item = '''\n.input {$item :string}\n.input {$position :integer}\n{{{$position}: {$item}}}'''",
    )];
    let catalog = build::catalog("Fixture", &read, "en").expect("compiles");
    assert_eq!(
        catalog.shape.parameters[0],
        [
            ("item".to_owned(), Kind::String),
            ("position".to_owned(), Kind::Integer)
        ]
    );
}

#[test]
fn a_bound_pack_holds_any_subset_and_complete_holds_all() {
    let shape = Shape {
        keys: vec!["back".to_owned(), "rows".to_owned()],
        parameters: vec![Vec::new(), vec![("count".to_owned(), Kind::Integer)]],
    };
    let subset = file("ru", "[messages]\nback = 'Назад'");
    assert!(build::bound_pack("Fixture", &shape, &subset, "ru", false).is_ok());
    let refused = build::bound_pack("Fixture", &shape, &subset, "ru", true)
        .err()
        .expect("complete refuses a missing message");
    assert!(
        refused.contains("`rows`") && refused.contains("complete"),
        "{refused}"
    );
    for (text, words) in [
        (
            "[messages]\nfront = 'x'",
            &["`front`", "no such message"][..],
        ),
        (
            "inherits = 'ru'\n[messages]\nback = 'x'",
            &["no `inherits`"][..],
        ),
        (
            "pending = ['rows']\n[messages]\nback = 'x'",
            &["no `pending`"][..],
        ),
    ] {
        let error = build::bound_pack("Fixture", &shape, &file("ru", text), "ru", false)
            .err()
            .expect("refused");
        for word in words {
            assert!(error.contains(word), "`{error}` lacks {word}");
        }
    }
    let not_a_tag = build::bound_pack("Fixture", &shape, &subset, "RU", false)
        .err()
        .expect("refused");
    assert!(not_a_tag.contains("not a tag"), "{not_a_tag}");
}
