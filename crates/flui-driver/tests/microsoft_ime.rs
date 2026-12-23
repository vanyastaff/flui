//! Japanese typed into the scenario app's form through Microsoft IME, on the desktop that takes
//! the user's input.
//!
//! `FLUI_MICROSOFT_IME` says that the user's first language is Japanese, so that an application
//! starts with that input method; without it the test is skipped, since it changes no setting of
//! the person's. Keys reach the app as `SendInput`'s virtual keys and the text services take them
//! from there, as from a keyboard.

use std::process::Command;

use flui_driver::os_input::OsDevice;
use flui_driver::{Driver, Locator, expect};

use crate::input_method_recording::recorded;
use crate::private_desktop::{self, LiveDesktop};
use crate::scenarios::{certify, press_keys};
use crate::windows_desktop::{give_keyboard, input_desktop_for, session};

/// The letters that write Tokyo, one key each.
const TOUKYOU: [&str; 7] = ["t", "o", "u", "k", "y", "o", "u"];

/// Presses the key that switches the input method on: an application starts with it off, and
/// types Latin letters.
fn switch_on(_live: &LiveDesktop) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
        VK_IME_ON,
    };
    let key = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VK_IME_ON,
                dwFlags: flags,
                ..Default::default()
            },
        },
    };
    let press = [key(KEYBD_EVENT_FLAGS(0)), key(KEYEVENTF_KEYUP)];
    #[expect(unsafe_code, reason = "presses a key the driver has no name for")]
    // SAFETY: fully initialized inputs, with the size of one.
    let sent = unsafe { SendInput(&press, i32::try_from(size_of::<INPUT>()).expect("small")) };
    assert_eq!(sent, 2, "the press went out");
}

/// What Windows says of its version, for the recording to name.
fn windows_version() -> String {
    let output = Command::new("cmd")
        .args(["/c", "ver"])
        .output()
        .expect("`ver` runs");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

static MISSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn value_is(driver: &mut Driver, field: &str, value: &str, why: &str) {
    expect(
        driver
            .main_window()
            .expect("a window")
            .locate(Locator::identifier(field)),
    )
    .to_have_value(value)
    .map_or_else(
        |error| {
            MISSED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            eprintln!("TRIAL miss, {why}: {error}");
        },
        |_| eprintln!("TRIAL as expected, {why}"),
    );
}

fn tap(driver: &mut Driver, field: &str) {
    driver
        .main_window()
        .expect("a window")
        .locate(Locator::identifier(field))
        .tap()
        .expect("a click on the field");
}

/// A person writes Japanese in the message: composes, corrects, converts, commits, breaks the
/// line, gives up, takes the syllable as it is, writes in the middle of a line, and leaves the
/// field while composing.
fn write_japanese(driver: &mut Driver, live: &LiveDesktop) {
    tap(driver, "message");
    switch_on(live);
    for (keys, value, why) in [
        (&TOUKYOU[..], "とうきょう", "composes"),
        (&["Backspace"], "とうきょ", "erases a syllable"),
        (&["u", " "], "東京", "converts"),
        (&["Enter"], "東京", "commits"),
        (&["Enter"], "東京\n", "breaks the line"),
        (&["k", "a"], "東京\nか", "composes in the next"),
        (&["Escape"], "東京\nか", "puts its suggestions away"),
        (&["Escape"], "東京\n", "gives up"),
        (&["k", "a", "Enter"], "東京\nか", "takes the syllable"),
        (&["ArrowLeft"], "東京\nか", "leaves an arrow to the field"),
        (&TOUKYOU, "東京\nとうきょうか", "composes inside a line"),
        (&[" ", "Enter"], "東京\n東京か", "commits there"),
        (&["k", "a"], "東京\n東京かか", "composes once more"),
    ] {
        press_keys(driver, keys);
        value_is(driver, "message", value, why);
    }
    tap(driver, "name");
    press_keys(driver, &TOUKYOU);
    press_keys(driver, &[" ", "Enter"]);
    value_is(driver, "name", "東京", "writes in the next field");
    value_is(
        driver,
        "message",
        "東京\n東京かか",
        "leaves what was composed in the field left, once",
    );
}

#[test]
fn japanese_is_written_through_microsoft_ime() {
    let live = private_desktop::require();
    if std::env::var_os("FLUI_MICROSOFT_IME").is_none() {
        eprintln!("skipped: FLUI_MICROSOFT_IME does not say that this desktop types Japanese");
        return;
    }
    if !input_desktop_for("microsoft_ime::japanese_is_written_through_microsoft_ime") {
        return;
    }
    let dir = tempfile::tempdir().expect("a temporary directory");
    let mut driver = session(&live, "form", &dir);
    give_keyboard(&live, &mut driver, "send");
    certify(
        &mut driver,
        "microsoft-ime",
        &[OsDevice::Keyboard, OsDevice::Mouse],
    );
    // The name has the focus as the form opens. It is left before the recording begins, which
    // holds the whole of each field it is to replay.
    press_keys(&mut driver, &["Tab", "Tab", "Tab"]);
    expect(
        driver
            .main_window()
            .expect("a window")
            .locate(Locator::identifier("updates")),
    )
    .to_be_focused()
    .expect("the button takes the focus");
    recorded(
        &mut driver,
        "win32_microsoft_ime_japanese",
        &format!(
            "Microsoft IME for Japanese on {}, driven through SendInput",
            windows_version()
        ),
        &["東京\n東京かか", "東京"],
        |driver| write_japanese(driver, &live),
    );
    assert_eq!(MISSED.load(std::sync::atomic::Ordering::Relaxed), 0);
}
