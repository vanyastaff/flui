//! Written by `flui_driver::explore`: the app ended with exit code 101: the headless app panicked: it would not go

use flui_driver::{Driver, Launch, Locator, TapParams, method};

#[test]
fn the_shop_closes() -> flui_driver::Result<()> {
    let mut driver = Driver::launch(Launch::headless(crate::explore::mended))?;
    driver.settle(std::time::Duration::from_millis(500))?;
    let last = driver.top_window()?.act::<method::ElementTap>(TapParams::new(Locator::identifier("quit")));
    match driver.settle(std::time::Duration::from_millis(500)) {
        Ok(()) => last.map(drop),
        // It may end here, as an app does whose last window closed.
        Err(flui_driver::Error::Gone { exit: Some(0), .. } | flui_driver::Error::ShuttingDown { .. }) => Ok(()),
        came => came,
    }
}
