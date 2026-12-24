//! Written by `flui_driver::explore`: callback_panic: three cannot leave at once

use flui_driver::{Driver, Launch, Locator};

#[test]
fn three_leave_the_basket_at_once() -> flui_driver::Result<()> {
    let mut driver = Driver::launch(Launch::headless(crate::explore::mended))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.locate(Locator::identifier("basket")).tap()?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.locate(Locator::identifier("more")).double_tap()?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.locate(Locator::identifier("more")).tap()?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.locate(Locator::identifier("empty")).tap()?;
    driver.settle(std::time::Duration::from_millis(500))?;
    for window in driver.windows()? {
        let failures = driver.window(window).log(None)?.entries;
        assert!(failures.is_empty(), "{failures:?}");
    }
    Ok(())
}
