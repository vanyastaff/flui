//! Chinese typed into the scenario app's form through the real IBus and Fcitx5, each with its
//! Pinyin engine, on a desktop of the test's own (`linux_desktop`).
//!
//! Keys reach the app through XTEST and the input method takes them from there, as on a person's
//! desktop: what it composes, commits and lets through comes back over D-Bus. A row names the
//! field's value after the keys, so an engine's candidate order is asked of "nihao" alone, whose
//! first candidate both give.

use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use flui_driver::os_input::OsDevice;
use flui_driver::{Driver, Locator, expect};

use crate::input_method_recording::recorded;
use crate::linux_desktop::{Children, Desktop, PATIENCE, available, give_keyboard};
use crate::scenarios::{certify, press_keys};

/// An input method on a [`Desktop`], ended with it.
struct InputMethod {
    /// Its name and version, and the engine it composes with.
    is: String,
    /// What names it in an application's environment.
    env: Vec<(&'static str, OsString)>,
    /// What the field shows while "nihao" is composed, and "ni".
    composing: [&'static str; 2],
    _process: Children,
}

/// `command` started on `desktop` with a home of its own, where `files` are written first.
fn start(desktop: &Desktop, mut command: Command, files: &[(&str, &str)]) -> Children {
    use std::os::unix::process::CommandExt as _;
    let home = desktop.runtime.path().join("input-method");
    for (file, content) in files {
        let file = home.join(file);
        std::fs::create_dir_all(file.parent().expect("a file in the home")).expect("its directory");
        std::fs::write(file, content).expect("the input method's file");
    }
    // IBus makes no parent of the directory its bus's socket goes to.
    std::fs::create_dir_all(home.join("cache")).expect("the cache's directory");
    let process = command
        .env("DISPLAY", &desktop.display)
        .env_remove("WAYLAND_DISPLAY")
        .env("DBUS_SESSION_BUS_ADDRESS", &desktop.bus)
        .env("XDG_RUNTIME_DIR", desktop.runtime.path())
        .env("HOME", &home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("XDG_CACHE_HOME", home.join("cache"))
        .env("XDG_DATA_HOME", home.join("data"))
        .env("GSETTINGS_BACKEND", "memory")
        .env("LC_ALL", "C.UTF-8")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .expect("the input method starts");
    Children(vec![process])
}

/// IBus with its Pinyin engine chosen, and its portal not started: the one the daemon asks the
/// session bus for as it starts does not find the daemon's address yet, so the application asks
/// for its own.
fn ibus(desktop: &Desktop) -> InputMethod {
    /// The engine of the package `ibus-libpinyin`.
    const PINYIN: &str = "libpinyin";
    let address = desktop.runtime.path().join("ibus-address");
    let mut daemon = Command::new("ibus-daemon");
    daemon
        .args([
            "--panel=disable",
            "--emoji-extension=disable",
            "--cache=none",
        ])
        .env("IBUS_ADDRESS_FILE", &address);
    let process = start(desktop, daemon, &[]);
    // `ibus` may fail with the engine chosen all the same (it lays out the keyboard after), so
    // the engine it then names is what says the choice was made.
    let ibus = |args: &[&str]| {
        let output = Command::new("ibus")
            .args(args)
            .env("IBUS_ADDRESS_FILE", &address)
            .env("DBUS_SESSION_BUS_ADDRESS", &desktop.bus)
            .env("DISPLAY", &desktop.display)
            .env("GSETTINGS_BACKEND", "memory")
            .stderr(Stdio::null())
            .output()
            .expect("`ibus` runs");
        String::from_utf8_lossy(&output.stdout).trim().to_owned()
    };
    let deadline = Instant::now() + PATIENCE;
    while ibus(&["engine"]) != PINYIN {
        assert!(Instant::now() < deadline, "IBus takes no engine");
        std::thread::sleep(Duration::from_millis(50));
        ibus(&["engine", PINYIN]);
    }
    desktop.activation_env("IBUS_ADDRESS_FILE", &address.display().to_string());
    InputMethod {
        is: format!("{} with libpinyin", ibus(&["version"])),
        env: vec![("XMODIFIERS", "@im=ibus".into())],
        composing: ["你好", "你"],
        _process: process,
    }
}

/// Fcitx5 with its Pinyin engine, which composes from the first key.
fn fcitx5(desktop: &Desktop) -> InputMethod {
    let mut daemon = Command::new("fcitx5");
    daemon.arg("--keep");
    let process = start(
        desktop,
        daemon,
        &[
            (
                "config/fcitx5/profile",
                "[Groups/0]\nName=Default\nDefault Layout=us\nDefaultIM=pinyin\n\n\
                 [Groups/0/Items/0]\nName=pinyin\nLayout=\n\n\
                 [GroupOrder]\n0=Default\n",
            ),
            ("config/fcitx5/config", "[Behavior]\nActiveByDefault=True\n"),
        ],
    );
    let deadline = Instant::now() + PATIENCE;
    while !desktop.owns("org.fcitx.Fcitx5") {
        assert!(Instant::now() < deadline, "Fcitx5 did not come up");
        std::thread::sleep(Duration::from_millis(50));
    }
    let version = Command::new("fcitx5")
        .arg("--version")
        .output()
        .expect("`fcitx5` runs");
    let version = String::from_utf8_lossy(&version.stdout);
    InputMethod {
        is: format!("Fcitx5 {} with its Pinyin engine", version.trim()),
        env: vec![("XMODIFIERS", "@im=fcitx".into())],
        composing: ["ni hao", "ni"],
        _process: process,
    }
}

fn value_is(driver: &mut Driver, field: &str, value: &str, why: &str) {
    expect(
        driver
            .main_window()
            .expect("a window")
            .locate(Locator::identifier(field)),
    )
    .to_have_value(value)
    .unwrap_or_else(|error| panic!("{why}: {error}"));
}

fn tap(driver: &mut Driver, field: &str) {
    driver
        .main_window()
        .expect("a window")
        .locate(Locator::identifier(field))
        .tap()
        .expect("a click on the field");
}

/// The form written in through `program`, and what it did recorded as `recording`. Skipped where
/// `program` is not installed, which fails where `FLUI_REQUIRE_INPUT_METHODS` is set.
fn chinese_is_written(program: &str, recording: &str, input_method: fn(&Desktop) -> InputMethod) {
    if !available(program) {
        assert!(
            std::env::var_os("FLUI_REQUIRE_INPUT_METHODS").is_none(),
            "FLUI_REQUIRE_INPUT_METHODS is set and {program} is missing"
        );
        eprintln!("skipped: no {program}");
        return;
    }
    let Some(desktop) = Desktop::start() else {
        return;
    };
    let method = input_method(&desktop);
    let mut driver = desktop.session_with("form", method.env.clone());
    value_is(&mut driver, "message", "", "the form shows");
    give_keyboard(&desktop.display);
    certify(&mut driver, program, &[OsDevice::Keyboard, OsDevice::Mouse]);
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
    let [_, ni] = method.composing;
    recorded(
        &mut driver,
        recording,
        &format!("{} on Xvfb, driven through XTEST", method.is),
        &[&format!("你好\nn你好{ni}i"), "你好"],
        |driver| write_chinese(driver, program, method.composing),
    );
}

/// A person writes Chinese in the message: composes, corrects, commits, breaks the line, gives up,
/// takes the letters as they are, picks a candidate in the middle of a line, and leaves the field
/// while composing.
fn write_chinese(driver: &mut Driver, program: &str, [nihao, ni]: [&str; 2]) {
    tap(driver, "message");
    for (keys, value, why) in [
        (&["n", "i", "h", "a", "o"][..], nihao.to_owned(), "composes"),
        (
            &["Backspace", "o", " "],
            "你好".to_owned(),
            "corrects, then commits",
        ),
        (&["Enter"], "你好\n".to_owned(), "breaks the line"),
        (&["n", "i"], format!("你好\n{ni}"), "composes in the next"),
        (&["Escape"], "你好\n".to_owned(), "gives up"),
        (&["n", "i"], format!("你好\n{ni}"), "composes again"),
        (&["Enter"], "你好\nni".to_owned(), "takes the letters"),
        (
            &["ArrowLeft", "n", "i", "h", "a", "o"],
            format!("你好\nn{nihao}i"),
            "composes inside a line",
        ),
        (&["1"], "你好\nn你好i".to_owned(), "picks a candidate"),
        (
            &["n", "i"],
            format!("你好\nn你好{ni}i"),
            "composes once more",
        ),
    ] {
        press_keys(driver, keys);
        value_is(driver, "message", &value, &format!("{program} {why}"));
    }
    tap(driver, "name");
    press_keys(driver, &["n", "i", "h", "a", "o", " "]);
    value_is(driver, "name", "你好", "the next field composes its own");
    value_is(
        driver,
        "message",
        &format!("你好\nn你好{ni}i"),
        "what was composed stays in the field left, once",
    );
}

#[test]
fn chinese_is_written_through_ibus() {
    chinese_is_written("ibus-daemon", "x11_ibus_pinyin", ibus);
}

#[test]
fn chinese_is_written_through_fcitx5() {
    chinese_is_written("fcitx5", "x11_fcitx5_pinyin", fcitx5);
}
