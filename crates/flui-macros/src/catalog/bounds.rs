//! The bounds of a catalog and a pack (ADR-0550 Failure paths): the macro
//! counts what it writes and refuses a catalog over a bound by name, so the
//! compile-time check never reaches the compiler's own limit.

use std::fmt::Write as _;
use std::path::PathBuf;

use super::build::{self, ReadFile};

fn file(tag: &str, text: String) -> ReadFile {
    ReadFile {
        path: PathBuf::from(format!("l10n/{tag}.toml")),
        shown: format!("l10n/{tag}.toml"),
        bytes: text.into_bytes(),
    }
}

fn messages(count: usize, text: &str) -> String {
    let mut toml = String::from("[messages]\n");
    for index in 0..count {
        let _ = writeln!(toml, "m{index} = '{text}'");
    }
    toml
}

#[test]
fn a_catalog_over_a_bound_is_refused_by_name() {
    let at_bound = [file("en", messages(build::MAX_MESSAGES, "x"))];
    assert!(build::catalog("Big", &at_bound, "en").is_ok());

    let over = [file("en", messages(build::MAX_MESSAGES + 1, "x"))];
    let refused = build::catalog("Big", &over, "en").err().expect("refused");
    assert!(
        refused.contains("`Big`") && refused.contains("4096"),
        "{refused}"
    );

    // A pack over 1 MiB of text.
    let long = "y".repeat(2048);
    let over_text = [file("en", messages(600, &long))];
    let refused = build::catalog("Wordy", &over_text, "en")
        .err()
        .expect("refused");
    assert!(
        refused.contains("`Wordy`") && refused.contains("1 MiB"),
        "{refused}"
    );

    // A pack over 65 536 program words: messages of three selectors.
    let mut program = String::from("[messages]\n");
    for index in 0..1500 {
        let _ = writeln!(
            program,
            "m{index} = '''\n.input {{$a :integer select=exact}}\n.input {{$b :integer select=exact}}\n.match $a $b\n0 0 {{{{a}}}}\n0 1 {{{{b}}}}\n1 0 {{{{c}}}}\n1 1 {{{{d}}}}\n* * {{{{e {{$a}} {{$b}}}}}}'''"
        );
    }
    let over_program = [file("en", program)];
    let refused = build::catalog("Busy", &over_program, "en")
        .err()
        .expect("refused");
    assert!(
        refused.contains("`Busy`") && refused.contains("program words"),
        "{refused}"
    );
}
