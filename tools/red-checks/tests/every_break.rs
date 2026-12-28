//! Every break that a test of the workspace names still applies to the code, and a test runs it.
//! Whether that test then fails is what `cargo run -p red-checks` tells: it builds for each one.

use std::path::Path;

use red_checks::Sources;

#[test]
fn every_break_still_finds_its_code_and_its_test() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let (mut found, mut faults) = (0, Vec::new());
    for sources in Sources::of_checkout(&root).expect("the sources are read") {
        // The tests of this tool hold breaks that break nothing.
        if sources.package == Path::new("tools/red-checks") {
            continue;
        }
        for named in sources.breaks().expect("the diffs read") {
            found += 1;
            let file = sources.package.join(&named.file);
            let applied = std::fs::read_to_string(root.join(&file))
                .map_err(|error| format!("{}: {error}", file.display()))
                .and_then(|text| named.apply(&text).map_err(|error| error.to_string()));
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
