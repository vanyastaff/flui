//! Runs a family of named scenarios inside one `#[test]`, so a failure names its case.
//!
//! Kept per R8 for shared-screen native suites (Win32 OLE drag, DWM backdrop material,
//! and Win32 host event sources) and tables cited by `platform-parity.toml`.

/// Runs every case even after one fails, then panics listing the failing case names.
pub(crate) fn run_table(table: &str, cases: &[(&str, fn())]) {
    let failed: Vec<&str> = cases
        .iter()
        .filter(|(_, case)| flui_foundation::panic::catch(*case).is_err())
        .map(|(name, _)| *name)
        .collect();
    assert!(failed.is_empty(), "{table}: failing cases: {failed:?}");
}
