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

/// The packages whose comments still name breaks in words, which a machine cannot try. A package
/// leaves the list with its last such comment, and no package enters it.
const IN_WORDS: [&str; 8] = [
    "flui-app",
    "flui-assets",
    "flui-driver",
    "flui-engine",
    "flui-native",
    "flui-widgets",
    "flui-cupertino",
    "flui-material",
];

#[test]
fn a_break_is_named_as_a_diff() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut faults = Vec::new();
    let mut found = Vec::new();
    for sources in Sources::of_checkout(&root).expect("the sources are read") {
        let package = sources.package.to_string_lossy().replace('\\', "/");
        // The tool's own files write such comments as text.
        let in_words = sources.in_words();
        if package == "tools/red-checks" || in_words.is_empty() {
            continue;
        }
        let name = package.rsplit('/').next().unwrap_or(&package).to_owned();
        if !IN_WORDS.contains(&name.as_str()) {
            for (file, line) in in_words {
                faults.push(format!("{package}/{}:{line}", file.display()));
            }
        }
        found.push(name);
    }
    assert!(
        faults.is_empty(),
        "a `Red-check:` that names its break in words alone; write it as a diff \
         (docs/testing.md, \"A break a test names\"):\n{}",
        faults.join("\n")
    );
    for package in IN_WORDS {
        assert!(
            found.iter().any(|with| with == package),
            "{package} has none left: take it off the list"
        );
    }
}
