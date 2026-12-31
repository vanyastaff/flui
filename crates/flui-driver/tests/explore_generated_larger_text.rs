//! Written by `flui_driver::explore`: view_panic in build: no room (at Notes (v15) < Semantics (v14) < AnchoredBox (v13) < Focus (v12) < Shortcuts (v11) < Actions (v10) < DefaultFocusTraversal (v9) < MediaQuery (v8))

use flui_driver::{Driver, Launch, Locator, TapParams, TextScale, method};

#[test]
fn a_note_has_room_for_larger_text() -> flui_driver::Result<()> {
    let mut driver = Driver::launch(Launch::headless(crate::explore_larger_text::mended))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier("open")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.set_text_scale(Some(TextScale::try_new(2.0).expect("a text scale")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    for window in driver.windows()? {
        let failures = driver.window(window).log(None)?.entries;
        assert!(failures.is_empty(), "{failures:?}");
    }
    Ok(())
}
