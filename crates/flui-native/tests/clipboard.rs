//! The headless host's clipboard runs the scenario every host's clipboard
//! runs: a concealed write pastes back and stays out of the history
//! (ADR-0152 §6). The in-memory clipboard keeps no history.

use flui_native::Platform as _;
use flui_native::testing::HeadlessPlatform;
use flui_native::testing::clipboard::{
    a_concealed_write_stays_out_of_history, read_at_once, write_unobserved,
};
use flui_platform::ClipboardWrite;

#[test]
fn a_concealed_write_stays_out_of_the_headless_history() {
    let platform = HeadlessPlatform::new();
    let clipboard = platform.clipboard();
    assert_eq!(
        a_concealed_write_stays_out_of_history(&*clipboard, read_at_once),
        Ok(())
    );
}

/// Every handle the headless platform hands out is the one clipboard its loop
/// holds: a write through one reads back through another taken later.
#[test]
fn every_headless_clipboard_handle_is_the_loops_one_clipboard() {
    let platform = HeadlessPlatform::new();
    let writer = platform.clipboard();
    write_unobserved(&*writer, ClipboardWrite::text("shared"));
    let reader = platform.clipboard();
    assert_eq!(read_at_once(&*reader).as_deref(), Some("shared"));
}
