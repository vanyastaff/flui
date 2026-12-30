//! Every break that a test of the workspace names still applies to the code, and a test runs it.
//! Whether that test then fails is what `cargo run -p red-checks` tells: it builds for each one.

use std::path::Path;

use red_checks::Sources;

#[test]
fn every_break_still_finds_its_code_and_its_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut found, mut faults) = (0, Vec::new());
    for sources in Sources::of_checkout(&root).expect("the sources are read") {
        for named in sources.breaks().expect("the diffs read") {
            found += 1;
            let file = named.file_from_checkout(&sources.package);
            let applied = std::fs::read_to_string(root.join(&file))
                .map_err(|error| format!("{}: {error}", file.display()))
                .and_then(|text| named.apply(&text).map_err(|error| format!("{error:#}")));
            let site = &named.site;
            let at = format!(
                "{}:{} {}",
                sources.package.join(&site.file).display(),
                site.lines.start,
                site.function
            );
            if let Err(error) = applied {
                faults.push(format!("{at}: {error}"));
            }
            if sources.test_of(site).is_none() {
                faults.push(format!("{at}: no test of the package runs it"));
            }
        }
    }
    assert!(found > 0, "the scan reads no break at all");
    assert!(
        faults.is_empty(),
        "a break its code outgrew: write what breaks the test now\n{}",
        faults.join("\n")
    );
}

#[test]
fn a_break_is_named_as_a_diff() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut faults = Vec::new();
    for sources in Sources::of_checkout(&root).expect("the sources are read") {
        // The tool's own files write such comments as text.
        if sources.package.ends_with("red-checks") {
            continue;
        }
        for (file, line) in sources.in_words() {
            faults.push(format!("{}:{line}", sources.package.join(file).display()));
        }
    }
    assert!(
        faults.is_empty(),
        "a `Red-check:` that names its break in words alone; write it as a diff \
         (docs/testing.md, \"A break a test names\"):\n{}",
        faults.join("\n")
    );
}
