//! The running test, by the names the standard harness and cargo give it.

/// The test the harness runs on a thread named `thread`; none on the process's main thread, which
/// it names after no test.
#[must_use]
pub fn test_on(thread: &str) -> Option<&str> {
    Some(thread).filter(|name| !name.is_empty() && *name != "main")
}

/// The test program whose executable's file stem is `stem`: without the `-` and 16 hexadecimal
/// digits cargo appends, which differ between builds.
#[must_use]
pub fn program_of(stem: &str) -> &str {
    match stem.rsplit_once('-') {
        Some((name, hash))
            if hash.len() == 16 && hash.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            name
        }
        _ => stem,
    }
}
