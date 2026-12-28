//! What a test of the driver waits for between its own calls.
//!
//! [`shows`] asks through a tester, as a scenario does, and a tester releases what its steps held as it ends.
//! Where that release would be one command more than the test means, in a trace it records or while keys of a
//! real keyboard are down, [`holds`] asks the driver alone.

use std::time::Duration;
#[cfg(any(target_os = "linux", windows))]
use std::time::Instant;

use flui_driver::protocol::client::Connection as _;
#[cfg(any(target_os = "linux", windows))]
use flui_driver::protocol::input::{DeviceClass, InputKind};
use flui_driver::protocol::locator::TextMatch;
use flui_driver::protocol::wait::{Condition, Expectation, WaitEnd};
use flui_driver::{Driver, Error, Locator, Result};
use flui_testing::scenario::Find;
use flui_testing::scenario::matcher::Matcher;

use crate::scenarios::steps;

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
/// How long an app started on a desktop has to show its first controls: it may be the first to load the
/// platform's fonts and drivers.
const START: Duration = Duration::from_secs(30);

/// Fails the test unless what `locator` names comes to be as `matcher` says.
#[track_caller]
pub fn shows(driver: &mut Driver, locator: Locator, matcher: Matcher) {
    if let Err(failed) = steps(driver, |t| {
        t.try_expect(&Find::from_locator(locator), matcher)
    }) {
        panic!("{failed}");
    }
}

#[cfg(any(target_os = "linux", target_os = "macos", windows))]
/// Fails the test unless `locator` comes to match one element of an app that has just started.
#[track_caller]
pub fn started(driver: &mut Driver, locator: Locator) {
    if let Err(failed) = holds_within(driver, meets(locator, Expectation::Count(1)), START) {
        panic!("the app shows its controls: {failed}");
    }
}

/// Waits until `condition` holds of the main window, as long as the session's expectations do.
///
/// # Errors
///
/// As [`holds_within`].
pub fn holds(driver: &mut Driver, condition: Condition) -> Result<()> {
    let limit = driver.expect_limit();
    holds_within(driver, condition, limit)
}

/// Waits until `condition` holds of the main window, `within` that long.
///
/// # Errors
///
/// [`Error::Expectation`] with the elements last seen when it did not.
pub fn holds_within(driver: &mut Driver, condition: Condition, within: Duration) -> Result<()> {
    let outcome = driver
        .main_window()?
        .wait_until(condition.clone(), within)?;
    if outcome.end == WaitEnd::Satisfied {
        return Ok(());
    }
    Err(Error::Expectation {
        expected: format!("{condition:?}"),
        actual: format!("{:?}", outcome.observation),
    })
}

/// That the elements `locator` matches are as `expect` says.
pub fn meets(locator: Locator, expect: Expectation) -> Condition {
    Condition::Matches { locator, expect }
}

/// That what `locator` matches is named `name`.
pub fn is_named(locator: Locator, name: &str) -> Condition {
    meets(locator, Expectation::Name(TextMatch::exact(name)))
}

/// Fails the test unless `field` comes to hold `value`, as `why` says it does.
#[cfg(any(target_os = "linux", windows))]
#[track_caller]
pub fn value_is(driver: &mut Driver, field: &str, value: &str, why: &str) {
    let written = Expectation::Value(TextMatch::exact(value));
    if let Err(failed) = holds(driver, meets(Locator::identifier(field), written)) {
        panic!("{why}: {failed}");
    }
}

/// The presses, lifts and cancels of `device` in the main window's journal, once the last contact has
/// ended there. A run that was interrupted returns without waiting for the app, which may still have
/// what the lane sent in the OS's queue; past the session's expectations' limit, what it has by then.
#[cfg(any(target_os = "linux", windows))]
pub fn contacts_once_ended(driver: &mut Driver, device: DeviceClass) -> Vec<InputKind> {
    let until = Instant::now() + driver.expect_limit();
    loop {
        let journal = driver
            .main_window()
            .expect("a window")
            .journal()
            .expect("the journal");
        let contacts: Vec<InputKind> = journal
            .entries
            .iter()
            .filter(|entry| entry.device == device)
            .map(|entry| entry.kind)
            .filter(|kind| {
                matches!(
                    kind,
                    InputKind::PointerDown | InputKind::PointerUp | InputKind::PointerCancel
                )
            })
            .collect();
        let has_ended = matches!(
            contacts.last(),
            Some(InputKind::PointerUp | InputKind::PointerCancel)
        );
        if has_ended || Instant::now() >= until {
            return contacts;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}
