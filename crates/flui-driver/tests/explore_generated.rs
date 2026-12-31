//! Written by `flui_driver::explore`: callback_panic: three cannot leave at once

use flui_driver::{Driver, Launch, Locator, TapParams, method};

#[test]
fn three_leave_the_basket_at_once() -> flui_driver::Result<()> {
    let mut driver = Driver::launch(Launch::headless(crate::explore::mended))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier("basket")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.act::<method::ElementDoubleTap>(TapParams::new(Locator::identifier("more")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier("more")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier("empty")))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    for window in driver.windows()? {
        let failures = driver.window(window).log(None)?.entries;
        assert!(failures.is_empty(), "{failures:?}");
    }
    Ok(())
}
