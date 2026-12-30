//! Written by `flui_driver::explore`: callback_panic: the roll ends

use flui_driver::{ActParams, ActionName, ArgumentValues, Driver, Launch, Locator, method};

#[test]
fn the_roll_ends() -> flui_driver::Result<()> {
    let mut driver = Driver::launch(Launch::headless(crate::press_arguments::mended))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    let _ = driver.top_window()?.act::<method::ElementPerformAction>(ActParams::new(Locator::identifier("print"), ActionName::Invoke).arguments(ArgumentValues::new().with("count", 12)).timeout_ms(500));
    driver.settle(std::time::Duration::from_millis(500))?;
    for window in driver.windows()? {
        let failures = driver.window(window).log(None)?.entries;
        assert!(failures.is_empty(), "{failures:?}");
    }
    Ok(())
}
