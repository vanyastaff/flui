//! What a comment says of a break, and where the code it changes stands.

use std::path::{Path, PathBuf};

use red_checks::{Break, Site, in_words};

const CODE: &str = "\
fn total(pixels: usize, held: usize) -> usize {
    if pixels == 0 {

        return held;
    }
    pixels + held
}
";

/// A test file whose one test names `diff`.
fn test_file(diff: &str) -> String {
    let said = diff
        .lines()
        .fold(String::new(), |said, line| said + "    /// " + line + "\n");
    format!(
        "mod tests {{\n    /// Both count.\n    ///\n    /// Red-check: count one.\n    \
         /// ```diff\n{said}    /// ```\n    #[test]\n    #[ignore = \"slow (very)\"]\n    \
         fn both_count() {{\n        assert_eq!(total(1, 2), 3);\n    }}\n}}\n"
    )
}

fn named(diff: &str) -> Break {
    let breaks = Break::all_in(Path::new("tests/total.rs"), &test_file(diff)).expect("a diff");
    let [named] = <[Break; 1]>::try_from(breaks).expect("one break");
    named
}

fn refusal(diff: &str) -> String {
    let refused = Break::all_in(Path::new("tests/total.rs"), &test_file(diff));
    format!("{:#}", refused.expect_err("no break"))
}

#[test]
fn a_break_replaces_the_lines_it_names() {
    let named = named("src/lib.rs\n-        pixels + held\n+        pixels");
    assert_eq!(
        named.file_from_checkout(Path::new("crates/total")),
        PathBuf::from("crates/total/src/lib.rs")
    );
    assert_eq!(named.site.function, "both_count");
    assert_eq!(
        named.apply(CODE).expect("the line is there"),
        CODE.replace("    pixels + held", "pixels")
    );
}

/// A test may name several breaks, so one that it does not notice is told by what it changes.
#[test]
fn a_break_is_told_by_what_it_changes() {
    let named = named(
        "src/lib.rs\n-        pixels + held\n+        pixels\n@@\n-        return held;\n+        return 0;",
    );
    let told = "src/lib.rs\n- pixels + held\n+ pixels\n@@\n- return held;\n+ return 0;";
    assert_eq!(named.to_string(), told);
}

/// The code was reformatted since: other indentation, an empty line between.
#[test]
fn a_line_is_found_whatever_its_indentation() {
    let named = named("src/lib.rs\n     if pixels == 0 {\n-return held;\n+return 0;");
    let broken = named.apply(CODE).expect("the lines are there");
    assert!(
        broken.contains("if pixels == 0 {\nreturn 0;\n    }\n"),
        "{broken}"
    );
}

#[test]
fn a_break_the_code_outgrew_is_refused() {
    let gone = named("src/lib.rs\n-pixels * held\n+pixels").apply(CODE);
    let gone = format!("{:#}", gone.expect_err("no such line"));
    assert!(
        gone.contains("no longer has the lines:\npixels * held"),
        "{gone}"
    );

    let twice = named("src/lib.rs\n-return held;\n+return 0;").apply(&CODE.repeat(2));
    let twice = format!("{:#}", twice.expect_err("two such lines"));
    assert!(twice.contains("more than once"), "{twice}");
}

#[test]
fn a_diff_that_breaks_nothing_is_refused() {
    for (diff, reason) in [
        ("-pixels + held\n+pixels", "the file it changes"),
        ("src/lib.rs\n+pixels", "a line of the code"),
        ("src/lib.rs\n pixels + held", "changes something"),
        ("../other/src/lib.rs\n-pixels", "a file of the checkout"),
        ("//src/../../lib.rs\n-pixels", "a file of the checkout"),
    ] {
        let refused = refusal(diff);
        assert!(refused.contains(reason), "{diff}: {refused}");
        assert!(refused.contains("tests/total.rs:4"), "{refused}");
    }
    let open = "/// Red-check: count one.\n/// ```diff\n/// src/lib.rs\n#[test]\nfn a() {\n}\n";
    let open = Break::all_in(Path::new("a.rs"), open).expect_err("not closed");
    assert!(format!("{open:#}").contains("not closed"), "{open:#}");
}

/// A test of one package may hold the code of a package under it.
#[test]
fn a_break_after_a_slash_changes_a_file_of_the_checkout() {
    let named = named("/crates/held/src/lib.rs\n-pixels + held\n+pixels");
    assert_eq!(
        named.file_from_checkout(Path::new("crates/total")),
        PathBuf::from("crates/held/src/lib.rs")
    );
}

/// The words may follow a sentence on its line: a diff under them is not passed over in silence.
#[test]
fn a_red_check_inside_a_line_names_its_break() {
    let text = "/// Both count. Red-check: count one.\n/// ```diff\n/// src/lib.rs\n/// -pixels + held\n\
                /// +pixels\n/// ```\n#[test]\nfn both_count() {\n}\n";
    let breaks = Break::all_in(Path::new("a.rs"), text).expect("read");
    assert_eq!(breaks.len(), 1);
}

/// Another spelling of the words would leave its diff unread.
#[test]
fn a_diff_under_misspelled_words_is_refused() {
    let text = "/// Both count.\n/// Red-check (count one): 1.\n/// ```diff\n/// src/lib.rs\n\
                /// -pixels\n/// ```\n#[test]\nfn both_count() {\n}\n";
    let refused = Break::all_in(Path::new("a.rs"), text).expect_err("unread");
    assert!(
        format!("{refused:#}").contains("says `Red-check:`"),
        "{refused:#}"
    );
}

/// The same beside words that are read: their diff would be the only one tried.
#[test]
fn misspelled_words_over_a_break_that_is_read_are_refused() {
    let text = "/// Red-check (count one): 1.\n/// ```diff\n/// src/lib.rs\n/// -pixels\n/// ```\n\
                /// Red-check: count none.\n/// ```diff\n/// src/lib.rs\n/// -held\n/// ```\n\
                #[test]\nfn both_count() {\n}\n";
    let refused = Break::all_in(Path::new("a.rs"), text).expect_err("unread");
    assert!(
        format!("{refused:#}").contains("says `Red-check:`"),
        "{refused:#}"
    );
}

/// Two places of one file between `@@` are broken at once.
#[test]
fn a_break_of_two_places_changes_both() {
    let broken = named("src/lib.rs\n-if pixels == 0 {\n+if held == 0 {\n@@\n-pixels + held\n+held")
        .apply(CODE)
        .expect("the lines are there");
    assert_eq!(
        broken,
        CODE.replace("    if pixels == 0 {", "if held == 0 {")
            .replace("    pixels + held", "held")
    );
    let refused = refusal("src/lib.rs\n-pixels + held\n+held\n@@\n if pixels == 0 {");
    assert!(refused.contains("changes something"), "{refused}");
}

/// A comment in words alone names nothing that a machine can break.
#[test]
fn a_comment_without_a_diff_names_no_break() {
    let text = "/// Red-check: count one.\n#[test]\nfn both_count() {\n}\n";
    assert_eq!(
        Break::all_in(Path::new("a.rs"), text).expect("read"),
        Vec::new()
    );
}

/// A case is a function without `#[test]`, which one test of the file runs from a table.
#[test]
fn a_test_names_the_cases_it_runs() {
    let text = "fn a_case() {\n}\n\nfn a_case_of_another() {\n}\n\n#[test]\nfn table() {\n    \
                run(&[a_case]);\n}\n";
    let tests = Site::tests_in(Path::new("a.rs"), text);
    let [table] = tests.as_slice() else {
        panic!("one test: {tests:?}");
    };
    assert_eq!((table.function.as_str(), &table.lines), ("table", &(8..11)));
    assert!(table.names(text, "a_case"));
    assert!(!table.names(text, "a_case_of_another"));
    assert!(!table.names(text, "case"));
}

#[test]
fn a_test_is_found_under_any_attribute_and_on_one_line() {
    let text = "#[test]\nfn short() {}\n\n#[test]\n#[should_panic(expected = \"a (\")]\n\
                // Slow.\nfn long() {\n    run();\n} // long\n\nfn other() {\n}\n";
    let tests = Site::tests_in(Path::new("a.rs"), text);
    let found: Vec<_> = tests
        .iter()
        .map(|test| (test.function.as_str(), test.lines.clone()))
        .collect();
    assert_eq!(found, [("short", 2..3), ("long", 7..10)]);
}

/// A break in words is one no diff follows, whatever stands around it: another break with a diff
/// under the same test, the end of the file, or a plain comment, which no diff belongs to.
///
/// Red-check: let a diff under a plain comment take it for read.
/// ```diff
/// src/scan.rs
/// -            if said.is_some() {
/// +            if true {
/// ```
/// Red-check: forget a break at the end of the file.
/// ```diff
/// src/scan.rs
/// -    found.extend(unread);
/// +    let _ = unread;
/// ```
#[test]
fn a_break_in_words_is_told_from_one_with_a_diff() {
    let diff = "/// ```diff\n/// src/a.rs\n/// -x\n/// ```\n";
    let rows = [
        (
            "with a diff",
            format!("/// Red-check: a.\n{diff}fn t() {{}}\n"),
            vec![],
        ),
        (
            "in words",
            "/// Red-check: a.\nfn t() {}\n".to_owned(),
            vec![1],
        ),
        (
            "in words before one with a diff",
            format!("/// Red-check: a.\n/// Red-check: b.\n{diff}fn t() {{}}\n"),
            vec![1],
        ),
        (
            "in words after one with a diff",
            format!("/// Red-check: a.\n{diff}/// Red-check: b.\nfn t() {{}}\n"),
            vec![6],
        ),
        (
            "a plain comment over a diff",
            format!("// Red-check: a.\n{diff}fn t() {{}}\n"),
            vec![1],
        ),
        (
            "at the end of the file",
            "fn t() {}\n/// Red-check: a.".to_owned(),
            vec![2],
        ),
        (
            "in a string",
            "fn t() { let a = \"Red-check: a\"; }\n".to_owned(),
            vec![],
        ),
    ];
    for (name, text, lines) in rows {
        assert_eq!(in_words(&text), lines, "{name}");
    }
}

/// What only one system builds is broken there: its diff says which, and a name that no run has
/// is refused rather than never tried.
///
/// Red-check: a system no run has is read as every system's.
/// ```diff
/// src/scan.rs
/// -                        system.is_empty() || SYSTEMS.contains(&system),
/// +                        true || SYSTEMS.contains(&system),
/// ```
#[test]
fn a_diff_names_the_system_that_builds_its_code() {
    let of = |system: &str| {
        let text = test_file("src/lib.rs\n-pixels + held\n+pixels").replace("```diff", system);
        Break::all_in(Path::new("tests/total.rs"), &text)
    };
    let system = |opening| of(opening).expect("a diff")[0].system();
    assert_eq!(system("```diff"), None);
    assert_eq!(system("```diff windows"), Some("windows"));
    let refused = format!("{:#}", of("```diff win32").expect_err("no such system"));
    assert!(refused.contains("not `win32`"), "{refused}");
    assert_eq!(
        in_words("/// Red-check: count one.\n/// ```diff macos\n"),
        [0_usize; 0]
    );
}
