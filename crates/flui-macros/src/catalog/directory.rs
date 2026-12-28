//! Where a catalog's directory is read from (ADR-0550 §2): beside the file
//! whose path literal names it, and nowhere else.

use std::path::PathBuf;

use super::files::beside;

#[test]
fn a_span_without_a_file_is_refused_by_name() {
    let refused = beside(None, "../l10n").expect_err("no file, no directory");
    assert!(
        refused.contains("`../l10n`") && refused.contains("no file"),
        "{refused}"
    );

    let read = beside(Some(PathBuf::from("/work/app/src/messages.rs")), "../l10n")
        .expect("beside its file");
    assert_eq!(read, PathBuf::from("/work/app/src/../l10n"));

    // A relative file is the compiler's working directory's.
    let relative = beside(Some(PathBuf::from("src/messages.rs")), "l10n").expect("relative");
    assert!(
        relative.is_absolute() && relative.ends_with("src/l10n"),
        "{relative:?}"
    );
}
