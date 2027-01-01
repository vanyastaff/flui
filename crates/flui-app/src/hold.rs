//! A thread held up for a set time in a test, where the time is what the test is about.

/// Holds this thread up for `length`. What the test looks at has to outlast the hold: a call that
/// waits for this thread, a deadline that passes meanwhile, a moment for something wrong to happen
/// in.
#[expect(
    clippy::disallowed_methods,
    reason = "ADR-0634: the length of the hold is what the test is about, no event ends it"
)]
pub(crate) fn hold_for(length: std::time::Duration) {
    std::thread::sleep(length);
}
