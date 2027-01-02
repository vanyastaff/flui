//! The Chrome lane on every host: its tables (keys, the commands of each event in the state before it,
//! input-method steps, screenshots) and, against a stand-in browser behind a pair of pipes
//! (`ScriptedBrowser`), the session, the lane and the page's connection: one step a move, held
//! input released or named, answers matched by id, a browser that stops reading or goes heard of in bounded
//! time, the canvas located and captured.

use crate::hold::hold_for;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use base64::Engine as _;
use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::chrome::devices::Devices;
use flui_driver::lane::chrome::{PAGE_ROOM, ime, keys, screenshot};
use flui_driver::protocol::act::EffectKind;
use flui_driver::protocol::geometry::LogicalPoint;
use flui_driver::protocol::input::{
    ActionSequence, ImeAction, InputSource, KeyAction, PointerAction, PointerButton, PointerDevice,
    TapParams,
};
use flui_driver::protocol::locator::{Locator, Target};
use flui_driver::protocol::method::{self, Method};
use flui_driver::protocol::tree::WindowId;
use flui_driver::protocol::window::{CaptureSource, Pixels, Screenshot};
use flui_driver::steps::OsEvent;
use flui_driver::testing::{BrowserReply, BrowserScript, Reply, Script, ScriptedBrowser};
use flui_driver::{Driver, Error, InputPath, InputPolicy, Isolation};
use serde_json::{Value, json};

// --- Tables ---

#[test]
fn a_key_is_named_as_a_us_keyboard_has_it() {
    // The name, then the key, its code, its virtual key and its text.
    for (name, key) in [
        ("Enter", Some(("Enter", "Enter", 13, Some("\r")))),
        ("Tab", Some(("Tab", "Tab", 9, None))),
        ("Control", Some(("Control", "ControlLeft", 17, None))),
        ("Meta", Some(("Meta", "MetaLeft", 91, None))),
        ("ArrowLeft", Some(("ArrowLeft", "ArrowLeft", 37, None))),
        ("F12", Some(("F12", "F12", 123, None))),
        ("a", Some(("a", "KeyA", 65, Some("a")))),
        ("A", Some(("A", "KeyA", 65, Some("A")))),
        ("!", Some(("!", "Digit1", 49, Some("!")))),
        (" ", Some((" ", "Space", 32, Some(" ")))),
        ("日", Some(("日", "", 0, Some("日")))),
        ("CapsLock", Some(("CapsLock", "CapsLock", 20, None))),
        ("F13", None),
        ("ab", None),
        ("\u{7}", None),
        ("", None),
    ] {
        let found = keys::Key::named(name);
        let found = found
            .as_ref()
            .map(|key| (&*key.name, key.code, key.virtual_key, key.text.as_deref()));
        assert_eq!(found, key, "{name:?}");
    }
}

fn mouse(to: (i32, i32)) -> OsEvent {
    OsEvent::PointerMove {
        pointer: "m".into(),
        device: PointerDevice::Mouse,
        to: DevicePoint::new(to.0, to.1),
    }
}

fn down(pointer: &str, device: PointerDevice, at: (i32, i32)) -> OsEvent {
    OsEvent::PointerDown {
        pointer: pointer.into(),
        device,
        button: PointerButton::Primary,
        at: DevicePoint::new(at.0, at.1),
    }
}

fn up(pointer: &str, device: PointerDevice, at: (i32, i32)) -> OsEvent {
    OsEvent::PointerUp {
        pointer: pointer.into(),
        device,
        button: PointerButton::Primary,
        at: DevicePoint::new(at.0, at.1),
    }
}

fn key_down(name: &str) -> OsEvent {
    OsEvent::KeyDown(name.into())
}

fn key_up(name: &str) -> OsEvent {
    OsEvent::KeyUp(name.into())
}

/// The fields of `value` that `expected` names.
fn named(value: &Value, expected: &Value) -> Value {
    expected
        .as_object()
        .expect("the fields expected")
        .keys()
        .map(|field| (field.clone(), value[field].clone()))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// The commands of `event` after the events `before` it, all of which Chrome answered.
fn after(before: &[OsEvent], event: &OsEvent, ratio: f64) -> Vec<(&'static str, Value)> {
    let mut devices = Devices::new();
    for event in before {
        devices.commands(event, ratio).expect("an event before");
        devices.record(event, ratio);
    }
    devices.commands(event, ratio).expect("the event")
}

/// Each event as its commands in the state the events before it left.
#[test]
fn an_event_is_its_commands_in_the_state_before_it() {
    use PointerDevice::{Mouse, Pen, Touch};

    const MOUSE: &str = "Input.dispatchMouseEvent";
    const KEY: &str = "Input.dispatchKeyEvent";
    const TOUCH: &str = "Input.dispatchTouchEvent";
    let pause = |ms| OsEvent::Pause(Duration::from_millis(ms));
    let text = |text: &str| OsEvent::Text(text.into());
    let click = |at| [down("m", Mouse, at), up("m", Mouse, at)];
    let row = |method: &'static str, fields: Value| vec![(method, fields)];
    // What the row shows, the events before, the event, and each of its commands with fields of it.
    type Row = (
        &'static str,
        Vec<OsEvent>,
        OsEvent,
        Vec<(&'static str, Value)>,
    );
    let rows: Vec<Row> = vec![
        (
            "a position is a fraction of a CSS pixel",
            vec![],
            mouse((201, 101)),
            row(
                MOUSE,
                json!({ "type": "mouseMoved", "x": 100.5, "y": 50.5, "button": "none", "buttons": 0, "pointerType": "mouse", "force": null }),
            ),
        ),
        (
            "a wheel turns by fractions too",
            vec![],
            OsEvent::Scroll {
                at: DevicePoint::new(301, 41),
                delta_x: 0,
                delta_y: 81,
            },
            row(
                MOUSE,
                json!({ "type": "mouseWheel", "x": 150.5, "y": 20.5, "deltaX": 0.0, "deltaY": 40.5 }),
            ),
        ),
        (
            "a press",
            vec![mouse((20, 20))],
            down("m", Mouse, (20, 20)),
            row(
                MOUSE,
                json!({ "type": "mousePressed", "x": 10.0, "button": "left", "buttons": 1, "clickCount": 1 }),
            ),
        ),
        (
            "a drag names the button that is down",
            vec![down("m", Mouse, (20, 20))],
            mouse((60, 20)),
            row(
                MOUSE,
                json!({ "type": "mouseMoved", "x": 30.0, "button": "left", "buttons": 1 }),
            ),
        ),
        (
            "a release has the count of its press",
            [&click((20, 20))[..], &[down("m", Mouse, (20, 20))]].concat(),
            up("m", Mouse, (20, 20)),
            row(
                MOUSE,
                json!({ "type": "mouseReleased", "button": "left", "buttons": 0, "clickCount": 2 }),
            ),
        ),
        (
            "a press near the last, within half a second, counts on",
            [&click((20, 20))[..], &[pause(500)]].concat(),
            down("m", Mouse, (24, 20)),
            row(MOUSE, json!({ "clickCount": 2 })),
        ),
        (
            "one too far is the first",
            click((20, 20)).to_vec(),
            down("m", Mouse, (25, 20)),
            row(MOUSE, json!({ "clickCount": 1 })),
        ),
        (
            "one too late is the first",
            [&click((20, 20))[..], &[pause(501)]].concat(),
            down("m", Mouse, (20, 20)),
            row(MOUSE, json!({ "clickCount": 1 })),
        ),
        (
            "one of another button is the first",
            click((20, 20)).to_vec(),
            OsEvent::PointerDown {
                pointer: "m".into(),
                device: Mouse,
                button: PointerButton::Secondary,
                at: DevicePoint::new(20, 20),
            },
            row(
                MOUSE,
                json!({ "button": "right", "buttons": 2, "clickCount": 1 }),
            ),
        ),
        (
            "a pen is a mouse of its own kind",
            vec![],
            down("p", Pen, (20, 20)),
            row(
                MOUSE,
                json!({ "type": "mousePressed", "pointerType": "pen", "force": 0.5 }),
            ),
        ),
        (
            "a release of what is not down is nothing",
            vec![],
            up("m", Mouse, (20, 20)),
            vec![],
        ),
        (
            "a contact",
            vec![],
            down("t", Touch, (20, 20)),
            row(
                TOUCH,
                json!({ "type": "touchStart", "touchPoints": [{ "id": 0, "x": 10.0, "y": 10.0 }] }),
            ),
        ),
        (
            "a second contact beside the first",
            vec![down("t", Touch, (20, 20))],
            down("u", Touch, (40, 40)),
            row(
                TOUCH,
                json!({ "type": "touchStart", "touchPoints": [{ "id": 0, "x": 10.0, "y": 10.0 }, { "id": 1, "x": 20.0, "y": 20.0 }] }),
            ),
        ),
        (
            "one contact lifted, the other down",
            vec![down("t", Touch, (20, 20)), down("u", Touch, (40, 40))],
            up("t", Touch, (20, 20)),
            row(
                TOUCH,
                json!({ "type": "touchEnd", "touchPoints": [{ "id": 0, "x": 10.0, "y": 10.0 }] }),
            ),
        ),
        (
            "a finger that touches nothing is nowhere",
            vec![],
            OsEvent::PointerMove {
                pointer: "t".into(),
                device: Touch,
                to: DevicePoint::new(1, 1),
            },
            vec![],
        ),
        (
            "a key types its text",
            vec![],
            key_down("a"),
            row(
                KEY,
                json!({ "type": "keyDown", "key": "a", "code": "KeyA", "text": "a", "modifiers": 0, "autoRepeat": null }),
            ),
        ),
        (
            "a second press is a repeat",
            vec![key_down("a")],
            key_down("a"),
            row(
                KEY,
                json!({ "type": "keyDown", "text": "a", "autoRepeat": true }),
            ),
        ),
        (
            "under Shift a key has its other character",
            vec![key_down("Shift")],
            key_down("1"),
            row(
                KEY,
                json!({ "type": "keyDown", "key": "!", "code": "Digit1", "text": "!", "modifiers": 8 }),
            ),
        ),
        (
            "a capital carries Shift's bit",
            vec![],
            key_down("A"),
            row(
                KEY,
                json!({ "key": "A", "code": "KeyA", "text": "A", "modifiers": 8 }),
            ),
        ),
        (
            "under Control a key is a shortcut",
            vec![key_down("Control")],
            key_down("c"),
            row(
                KEY,
                json!({ "type": "rawKeyDown", "key": "c", "text": null, "modifiers": 2 }),
            ),
        ),
        (
            "a modifier's release carries its bit no more",
            vec![key_down("Control")],
            key_up("Control"),
            row(
                KEY,
                json!({ "type": "keyUp", "key": "Control", "modifiers": 0 }),
            ),
        ),
        (
            "a click under Control",
            vec![key_down("Control")],
            down("m", Mouse, (20, 20)),
            row(MOUSE, json!({ "modifiers": 2 })),
        ),
        (
            "text is its keys, and a cluster no key types is inserted",
            vec![],
            text("hé👨\u{200d}👩\n"),
            vec![
                (KEY, json!({ "type": "keyDown", "text": "h" })),
                (KEY, json!({ "type": "keyUp", "key": "h" })),
                (KEY, json!({ "type": "keyDown", "text": "é" })),
                (KEY, json!({ "type": "keyUp", "key": "é" })),
                ("Input.insertText", json!({ "text": "👨\u{200d}👩" })),
                (
                    KEY,
                    json!({ "type": "keyDown", "key": "Enter", "text": "\r" }),
                ),
                (KEY, json!({ "type": "keyUp", "key": "Enter" })),
            ],
        ),
        ("a pause is waited out", vec![], pause(16), vec![]),
        // The empty composition would delete what the field has selected.
        (
            "nor is a composition of no text",
            vec![],
            composing(""),
            vec![],
        ),
        (
            "a cancel with nothing composed is nothing",
            vec![],
            OsEvent::Composition(ImeAction::Cancel),
            vec![],
        ),
        (
            "a cancel of what is composed",
            vec![composing("に")],
            OsEvent::Composition(ImeAction::Cancel),
            row("Input.imeSetComposition", json!({ "text": "" })),
        ),
    ];
    for (what, before, event, expected) in rows {
        let commands = after(&before, &event, 2.0);
        assert_eq!(commands.len(), expected.len(), "{what}: {commands:?}");
        for ((method, params), (expected_method, fields)) in commands.iter().zip(&expected) {
            assert_eq!(method, expected_method, "{what}");
            assert_eq!(&named(params, fields), fields, "{what}");
        }
    }
}

fn composing(text: &str) -> OsEvent {
    OsEvent::Composition(ImeAction::SetComposition {
        text: text.into(),
        cursor: None,
        caret_hidden: false,
    })
}

#[test]
fn what_no_device_can_do_is_refused_by_name() {
    let back = PointerButton::Secondary;
    for (before, event, named) in [
        (None, key_down("F13"), "os_key_F13"),
        (
            None,
            OsEvent::Text("a\u{1b}b".into()),
            "os_text_control_character",
        ),
        // Half of the text would be shortcuts.
        (
            Some("Control"),
            OsEvent::Text("ab".into()),
            "os_text_under_a_modifier",
        ),
        (
            Some("Alt"),
            OsEvent::Text("ab".into()),
            "os_text_under_a_modifier",
        ),
        (
            None,
            OsEvent::PointerDown {
                pointer: "t".into(),
                device: PointerDevice::Touch,
                button: back,
                at: DevicePoint::new(1, 1),
            },
            "os_button_secondary",
        ),
        (None, OsEvent::KeyUp("F13".into()), "os_key_F13"),
    ] {
        let mut devices = Devices::new();
        if let Some(held) = before {
            devices.record(&key_down(held), 1.0);
        }
        let refused = devices.commands(&event, 1.0);
        assert!(
            matches!(&refused, Err(Error::NotSupported { capability: Some(capability), .. }) if capability == named),
            "{event:?}: {refused:?}"
        );
    }
    // An input method takes what is typed or pressed while it composes; what lets go is let through.
    let mut devices = Devices::new();
    devices.record(&key_down("Shift"), 1.0);
    devices.record(&composing("に"), 1.0);
    let press = down("m", PointerDevice::Mouse, (1, 1));
    for event in [key_down("a"), OsEvent::Text("a".into()), press] {
        let refused = devices.commands(&event, 1.0);
        assert!(
            matches!(&refused, Err(Error::NotSupported { capability: Some(capability), .. }) if capability == "os_input_while_composing"),
            "{event:?}: {refused:?}"
        );
    }
    let lifted = devices.commands(&key_up("Shift"), 1.0);
    assert_eq!(lifted.expect("a release").len(), 1);
    for ratio in [0.0, -1.0, f64::NAN, f64::INFINITY] {
        assert!(
            matches!(
                Devices::new().commands(&mouse((1, 1)), ratio),
                Err(Error::InvalidArgument { .. })
            ),
            "ratio {ratio}"
        );
    }
}

/// A release lets go of what is recorded, each by its own command, and forgets it as Chrome takes it.
#[test]
fn a_release_lets_go_of_what_is_recorded_and_of_nothing_else() {
    use PointerDevice::{Mouse, Touch};

    let mut devices = Devices::new();
    assert!(devices.releases().is_empty(), "nothing is held");
    for event in [
        key_down("Shift"),
        key_down("a"),
        mouse((4, 6)),
        down("m", Mouse, (4, 6)),
        down("t", Touch, (8, 8)),
        down("u", Touch, (9, 9)),
        composing("に"),
    ] {
        devices.record(&event, 2.0);
    }
    devices.record_unanswered(&key_down("b"), 2.0);
    devices.record(&composing("に"), 2.0);
    let releases = devices.releases();
    let summary: Vec<(Vec<String>, &str, Value)> = releases
        .iter()
        .map(|release| {
            let (method, params) = &release.command;
            (release.what.clone(), *method, params.clone())
        })
        .collect();
    for ((what, method, params), (expected_what, expected_method, fields)) in summary.iter().zip([
        (
            vec!["an input-method composition"],
            "Input.imeSetComposition",
            json!({ "text": "" }),
        ),
        (
            vec!["possibly b"],
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "code": "KeyB", "modifiers": 8 }),
        ),
        (
            vec!["a"],
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "code": "KeyA", "modifiers": 8 }),
        ),
        (
            vec!["Shift"],
            "Input.dispatchKeyEvent",
            json!({ "type": "keyUp", "key": "Shift", "modifiers": 0 }),
        ),
        (
            vec!["m primary"],
            "Input.dispatchMouseEvent",
            json!({ "type": "mouseReleased", "x": 2.0, "y": 3.0, "buttons": 0, "modifiers": 0 }),
        ),
        (
            vec!["t primary", "u primary"],
            "Input.dispatchTouchEvent",
            json!({ "type": "touchCancel", "touchPoints": [] }),
        ),
    ]) {
        assert_eq!(what, &expected_what);
        assert_eq!(*method, expected_method);
        assert_eq!(named(params, &fields), fields, "{what:?}");
    }
    assert_eq!(releases.len(), 6);
    for release in &releases {
        devices.let_go(release);
    }
    assert!(devices.releases().is_empty(), "all of it was let go of");

    // A document that ends takes all of it along but the contact, which is Chrome's own.
    devices.record(&key_down("a"), 1.0);
    devices.record(&down("t", Touch, (8, 8)), 1.0);
    devices.end_document();
    devices.end_document();
    let [left] = &*devices.releases() else {
        panic!("the contact alone: {devices:?}");
    };
    assert_eq!(left.command.1["type"], "touchCancel");
    devices.let_go(left);
    assert_eq!(devices, Devices::new());

    // One whose answer never came is named once, and left.
    devices.record_unanswered(&composing("に"), 2.0);
    assert_eq!(devices.releases(), Vec::new());
    assert_eq!(
        devices.leave_open().as_deref(),
        Some("possibly an input-method composition")
    );
    assert_eq!(devices.leave_open(), None);
}

#[test]
fn a_composition_step_is_its_devtools_command() {
    let set = |text: &str, cursor: Option<u32>, caret_hidden: bool| ImeAction::SetComposition {
        text: text.into(),
        cursor,
        caret_hidden,
    };
    // A cursor counts characters; Chrome counts UTF-16 units, two for 𠮷.
    assert_eq!(
        ime::devtools_command(&set("𠮷あ", Some(1), false)).expect("a composition"),
        (
            "Input.imeSetComposition",
            json!({ "text": "𠮷あ", "selectionStart": 2, "selectionEnd": 2 })
        )
    );
    assert_eq!(
        ime::devtools_command(&set("にほん", None, false))
            .expect("a composition")
            .1["selectionStart"],
        3
    );
    assert_eq!(
        ime::devtools_command(&set("にほん", Some(1), true))
            .expect("a hidden caret")
            .1["selectionEnd"],
        3,
        "a hidden caret sits at the end"
    );
    assert!(matches!(
        ime::devtools_command(&set("に", Some(2), false)),
        Err(Error::InvalidArgument { .. })
    ));
    assert_eq!(
        ime::devtools_command(&ImeAction::Commit {
            text: "日本".into()
        })
        .expect("a commit"),
        ("Input.insertText", json!({ "text": "日本" }))
    );
    assert_eq!(
        ime::devtools_command(&ImeAction::Cancel).expect("a cancel"),
        (
            "Input.imeSetComposition",
            json!({ "text": "", "selectionStart": 0, "selectionEnd": 0 })
        )
    );
    assert!(ime::composing_after(&set("に", None, false)));
    assert!(!ime::composing_after(&set("", None, false)));
    assert!(!ime::composing_after(&ImeAction::Commit {
        text: "日".into()
    }));
    assert!(!ime::composing_after(&ImeAction::Cancel));
}

/// A PNG of `width` by `height` pixels of `color` and `depth`, filled by `pixel`.
fn png(width: u32, height: u32, color: png::ColorType, data: &[u8]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, width, height);
    encoder.set_color(color);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a header");
    writer.write_image_data(data).expect("the pixels");
    writer.finish().expect("the end");
    bytes
}

fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[test]
fn a_screenshot_is_decoded_to_rgba_within_its_bounds() {
    let rgba = png(2, 1, png::ColorType::Rgba, &[1, 2, 3, 4, 5, 6, 7, 8]);
    let capture = screenshot::decode(&base64(&rgba)).expect("an RGBA screenshot");
    assert_eq!((capture.width(), capture.height()), (2, 1));
    assert_eq!(capture.pixel(1, 0), Some([5, 6, 7, 8]));
    let rgb = png(1, 1, png::ColorType::Rgb, &[9, 8, 7]);
    assert_eq!(
        screenshot::decode(&base64(&rgb))
            .expect("an RGB screenshot")
            .pixel(0, 0),
        Some([9, 8, 7, 255])
    );
    let gray = png(1, 1, png::ColorType::GrayscaleAlpha, &[100, 50]);
    assert_eq!(
        screenshot::decode(&base64(&gray))
            .expect("a gray screenshot")
            .pixel(0, 0),
        Some([100, 100, 100, 50])
    );
    // A header naming more pixels than a capture takes is refused before any pixel is decoded:
    // the few bytes of image data after it could never fill it.
    let mut header = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut header, 10_000, 10_000);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().expect("a header");
        writer
            .write_chunk(png::chunk::IDAT, &[0; 8])
            .expect("a scrap of image data");
        drop(writer);
    }
    let refused = screenshot::decode(&base64(&header));
    assert!(
        matches!(&refused, Err(Error::InvalidArgument { message, .. }) if message.contains("10000 x 10000")),
        "{refused:?}"
    );
    let long = "A".repeat(screenshot::MAX_BASE64 + 4);
    assert!(
        matches!(screenshot::decode(&long), Err(Error::InvalidArgument { message, .. }) if message.contains("bytes of base64")),
        "base64 past the bound is refused before it is decoded"
    );
    assert!(matches!(
        screenshot::decode("not base64!"),
        Err(Error::InvalidArgument { .. })
    ));
    assert!(matches!(
        screenshot::decode(&base64(b"not a png")),
        Err(Error::InvalidArgument { .. })
    ));
}

// --- Through a stand-in session ---

const WINDOW: &str = "w1";

/// The agent of a page with one 800 by 600 window at scale 1, which is delivered nothing.
fn page_agent() -> Script {
    page_delivered(&[])
}

/// The agent of the same page, delivered `input`: a wait is satisfied when it names all of it, as
/// the parts of its condition in order.
fn page_delivered(input: &[Value]) -> Script {
    let delivered = json!({ "all": input });
    Box::new(move |name, params| match name {
        "window.placement" => Reply::Result(json!({
            "window": WINDOW,
            "size": { "width": 800.0, "height": 600.0 },
            "scale": 1.0,
            "visible": true,
            "focused": true,
        })),
        "input.journal" => Reply::Result(json!({ "entries": [] })),
        "wait.until" => Reply::Result(json!({
            "end": if params["condition"] == delivered { "satisfied" } else { "unsatisfied" },
            "frames": 0,
            "observation": { "revision": 1, "count": 0 },
        })),
        _ => Reply::Result(json!({ "windows": [WINDOW] })),
    })
}

const METHODS: [&str; 4] = [
    method::WindowList::NAME,
    method::WindowPlacement::NAME,
    method::InputJournal::NAME,
    method::WaitUntil::NAME,
];

/// A browser that plays its part.
fn playing() -> BrowserScript {
    Box::new(|_, _| BrowserReply::Played)
}

/// A page whose agent answers by `agent` and is delivered nothing, in a browser that answers by `browser`.
fn browser_of(browser: BrowserScript) -> ScriptedBrowser {
    ScriptedBrowser::start(&METHODS, page_agent(), browser).expect("the stand-in starts")
}

fn attach(browser: &mut ScriptedBrowser) -> Driver {
    browser
        .attach(Duration::from_secs(5))
        .expect("the driver attaches to the page")
        .with_input_policy(InputPolicy::require(InputPath::Os))
}

fn is_lookup(method: &str, params: &Value) -> bool {
    method == "Runtime.evaluate"
        && params["expression"]
            .as_str()
            .is_some_and(|expression| expression.contains("getBoundingClientRect"))
}

/// Whether the command calls `what` on the page's connection.
fn is_call_of(what: &str, method: &str, params: &Value) -> bool {
    method == "Runtime.callFunctionOn"
        && params["functionDeclaration"]
            .as_str()
            .is_some_and(|function| function.contains(what))
}

/// The commands of the input domain a browser took, by what each did.
fn input_of(browser: &ScriptedBrowser) -> Vec<String> {
    browser
        .log()
        .input()
        .into_iter()
        .map(|(method, params)| match params["type"].as_str() {
            Some(kind) => kind.to_owned(),
            None => format!("{method} {}", params["text"]),
        })
        .collect()
}

fn window() -> WindowId {
    WINDOW.parse().expect("a window handle")
}

/// The release that failed after every event of a run went out, inside the partly sent call that
/// says the run may have run (`lane::send_guarded`).
fn release_failure<T>(refused: &Result<T, Error>) -> Option<&Error> {
    match refused {
        Err(Error::PartlySent { effect, first, .. }) => {
            assert_eq!(effect.sent, effect.total, "every event went out first");
            Some(&**first)
        }
        _ => None,
    }
}

fn press(at: LogicalPoint) -> ActionSequence {
    ActionSequence::new(vec![InputSource::Pointer {
        id: "scenario.mouse".into(),
        device: PointerDevice::Mouse,
        actions: vec![
            PointerAction::Move {
                to: at,
                duration_ms: 32,
                pressure: None,
            },
            PointerAction::Down {
                button: PointerButton::Primary,
                pressure: None,
            },
            PointerAction::Pause { duration_ms: 20 },
            PointerAction::Up {
                button: PointerButton::Primary,
            },
        ],
    }])
}

#[test]
fn a_page_is_reached_through_its_export_and_driven_one_step_a_move() {
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        page_delivered(&[
            json!({ "input": { "kind": "pointer_down", "count": 1 } }),
            json!({ "input": { "kind": "pointer_up", "count": 1 } }),
        ]),
        Box::new(|method, params| {
            // The canvas sits 10 CSS pixels down the viewport, as under a page's header.
            if is_lookup(method, params) {
                return BrowserReply::Result(ScriptedBrowser::canvas(0.0, 10.0, 800.0, 600.0, 1.0));
            }
            BrowserReply::Played
        }),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    assert_eq!(driver.lane_name(), Some("chrome"));
    assert_eq!(driver.isolation(), Isolation::HeadlessBrowser);
    let compositions = driver.lane_capabilities().is_some_and(|c| c.compositions);
    assert!(compositions, "the Chrome lane composes");
    let outcome = driver
        .window(window())
        .perform(press(LogicalPoint::new(100.0, 50.0)))
        .expect("the press goes through the lane");
    assert_eq!(outcome.via, InputPath::Os);
    assert_eq!(outcome.effect.kind, EffectKind::Ran, "{outcome:?}");

    let log = browser.log();
    // The launch object is installed before the page loads, in a document of the app's origin alone.
    let methods: Vec<String> = log.commands().into_iter().map(|(name, _)| name).collect();
    let at = |name: &str| methods.iter().position(|method| method == name);
    assert!(at("Page.addScriptToEvaluateOnNewDocument") < at("Page.navigate"));
    let preload = &log.of("Page.addScriptToEvaluateOnNewDocument")[0]["source"];
    assert!(
        preload
            .as_str()
            .is_some_and(|source| source.contains("location.origin !== \"http://127.0.0.1:1\"")),
        "{preload}"
    );
    // What the driver calls in the page, it calls in the app's own document.
    assert!(
        log.of("Runtime.evaluate")
            .iter()
            .all(|params| params["contextId"] == 1)
    );
    // The hello went as a line without its newline.
    let hello = &log.of("Runtime.callFunctionOn")[0];
    let line = hello["arguments"][0]["value"].as_str().expect("a line");
    assert!(line.contains("hello") && !line.ends_with('\n'), "{line}");
    // Two steps of the 32 ms move (from where it starts, which is where it ends), the press and
    // the release, each its own command.
    let sent: Vec<Value> = log
        .input()
        .into_iter()
        .map(|(_, params)| json!([params["type"], params["x"], params["y"]]))
        .collect();
    assert_eq!(
        sent,
        [
            json!(["mouseMoved", 100.0, 60.0]),
            json!(["mouseMoved", 100.0, 60.0]),
            json!(["mousePressed", 100.0, 60.0]),
            json!(["mouseReleased", 100.0, 60.0]),
        ],
        "and nothing was held at the end"
    );
}

#[test]
fn a_composition_goes_through_the_input_method() {
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        page_delivered(&[json!({ "typed": 2 })]),
        playing(),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    let composition = ActionSequence::new(vec![InputSource::Ime {
        actions: vec![
            ImeAction::SetComposition {
                text: "にほん".into(),
                cursor: None,
                caret_hidden: false,
            },
            ImeAction::Commit {
                text: "日本".into(),
            },
        ],
    }]);
    let outcome = driver
        .window(window())
        .perform(composition)
        .expect("the composition goes out");
    assert_eq!(outcome.via, InputPath::Os);
    // The app was delivered the text committed, and the run announced the keyboard.
    assert_eq!(outcome.effect.kind, EffectKind::Ran, "{outcome:?}");
    let announced = driver.take_announcements();
    assert!(
        announced.iter().any(|line| line.contains("keyboard")),
        "{announced:?}"
    );
    assert_eq!(
        browser.log().input(),
        [
            (
                "Input.imeSetComposition".to_owned(),
                json!({ "text": "にほん", "selectionStart": 3, "selectionEnd": 3 })
            ),
            ("Input.insertText".to_owned(), json!({ "text": "日本" })),
        ]
    );
}

fn held_keys() -> ActionSequence {
    ActionSequence::new(vec![InputSource::Keys {
        id: "keys".into(),
        actions: vec![KeyAction::Down {
            key: "Control".into(),
        }],
    }])
}

fn open_composition() -> ActionSequence {
    ActionSequence::new(vec![InputSource::Ime {
        actions: vec![ImeAction::SetComposition {
            text: "に".into(),
            cursor: None,
            caret_hidden: false,
        }],
    }])
}

/// What is held at a sequence's end is let go of, and one Chrome refuses to let go of is named.
#[test]
fn held_input_is_released_and_a_refused_release_names_what_stays_held() {
    for (sequence, sent, name) in [
        (held_keys(), ["rawKeyDown", "keyUp"], "Control"),
        (
            open_composition(),
            [
                "Input.imeSetComposition \"に\"",
                "Input.imeSetComposition \"\"",
            ],
            "an input-method composition",
        ),
    ] {
        let mut browser = browser_of(playing());
        let mut driver = attach(&mut browser);
        driver
            .window(window())
            .perform(sequence.clone())
            .expect("it is held, then let go of");
        assert_eq!(input_of(&browser), sent);

        let mut refusing = browser_of(Box::new(|method, params| {
            if params["type"] == "keyUp"
                || (method == "Input.imeSetComposition" && params["text"] == "")
            {
                return BrowserReply::Error("the tab is busy".into());
            }
            BrowserReply::Played
        }));
        let mut driver = attach(&mut refusing);
        let refused = driver.window(window()).perform(sequence);
        assert!(
            matches!(release_failure(&refused), Some(Error::ReleaseFailed { lane, held, message, .. })
                if lane == "chrome" && held == &[name.to_owned()] && message.contains("the tab is busy")),
            "{refused:?}"
        );
    }
}

/// A press the browser never answers, released after, is the browser's timeout: a tool on the
/// host that hung, never the app's agent leaving a call unanswered. It may have gone down, so it is let go
/// of, and named where Chrome refuses that.
#[test]
fn a_press_the_browser_does_not_answer_is_the_hosts_timeout_and_is_let_go_of() {
    let silent = |is_refused: bool| {
        browser_of(Box::new(move |_, params| match params["type"].as_str() {
            Some("mousePressed") => BrowserReply::Silent,
            Some("mouseReleased") if is_refused => BrowserReply::Error("refused".into()),
            _ => BrowserReply::Played,
        }))
    };
    let mut browser = silent(false);
    let mut refusing = silent(true);
    let unanswered = |browser: &mut ScriptedBrowser| {
        attach(browser)
            .window(window())
            .perform(press(LogicalPoint::new(10.0, 10.0)))
            .expect_err("the press had no answer")
    };
    let (timed_out, refused) = std::thread::scope(|threads| {
        let first = threads.spawn(|| unanswered(&mut browser));
        let second = unanswered(&mut refusing);
        (first.join().expect("the first press"), second)
    });
    assert!(
        matches!(
            timed_out,
            Error::Timeout {
                awaited: flui_driver::AwaitedCondition::Host,
                ..
            }
        ),
        "{timed_out:?}"
    );
    assert!(timed_out.may_have_run(), "{timed_out:?}");
    let sent = ["mouseMoved", "mouseMoved", "mousePressed", "mouseReleased"];
    assert_eq!(input_of(&browser), sent);
    // The driver tries again as it leaves.
    let tried = input_of(&refusing);
    assert_eq!(tried[..4], sent);
    assert!(
        tried[4..].iter().all(|kind| kind == "mouseReleased"),
        "{tried:?}"
    );

    match &refused {
        Error::ReleaseFailed { held, message, .. } => {
            assert_eq!(held, &["possibly scenario.mouse primary".to_owned()]);
            assert!(
                message.contains("did not answer"),
                "the send's failure is kept: {message}"
            );
        }
        other => panic!("the unanswered press is possibly held: {other:?}"),
    }
    assert!(
        refused.may_have_run(),
        "the unanswered press may have run: {refused:?}"
    );
    assert_eq!(
        refused.effect().map(|effect| effect.kind),
        Some(EffectKind::MayHaveRun)
    );
    assert!(
        !refused.is_cannot_verify(),
        "a timeout is a failure: {refused:?}"
    );
}

/// The requests of a page's connection are answered whatever comes between: an answer to an earlier command, a
/// message too long to read.
#[test]
fn an_answer_is_matched_by_its_id_and_a_message_past_the_bound_is_skipped() {
    let sends = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&sends);
    let mut browser = browser_of(Box::new(move |method, params| {
        if !is_call_of("this.send(line)", method, params) {
            return BrowserReply::Played;
        }
        // The hello is first.
        match counted.fetch_add(1, Ordering::SeqCst) {
            1 => BrowserReply::StaleFirst,
            2 => BrowserReply::OversizedFirst,
            _ => BrowserReply::Played,
        }
    }));
    let mut driver = attach(&mut browser);
    for what in ["a stale answer", "a message past the bound", "nothing"] {
        assert_eq!(
            driver.windows().expect(what),
            [window()],
            "the windows, past {what}"
        );
    }
    assert_eq!(sends.load(Ordering::SeqCst), 4);
}

/// A browser that goes answers every caller at once, and says so to every later one.
#[test]
fn a_browser_that_goes_ends_the_session_at_once() {
    let mut browser = browser_of(Box::new(|_, params| {
        if params["type"] == "mousePressed" {
            return BrowserReply::Gone;
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    let started = Instant::now();
    let gone = driver
        .window(window())
        .perform(press(LogicalPoint::new(10.0, 10.0)));
    assert!(
        matches!(&gone, Err(error) if error.to_string().contains("the browser ended")),
        "{gone:?}"
    );
    assert!(
        matches!(driver.windows(), Err(Error::Gone { .. })),
        "and every call after"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// A browser that stops reading is found out by the first caller that gives up, every later one hears of it at
/// once, and the driver leaves it in bounded time.
#[test]
fn a_browser_that_stops_reading_is_heard_of_and_left() {
    let mut browser = ScriptedBrowser::start(
        &[method::WindowList::NAME, method::ElementTap::NAME],
        page_agent(),
        Box::new(|method, params| {
            let is_list = is_call_of("this.send(line)", method, params)
                && params["arguments"][0]["value"]
                    .as_str()
                    .is_some_and(|line| line.contains("window.list"));
            if is_list {
                BrowserReply::Deaf
            } else {
                BrowserReply::Played
            }
        }),
    )
    .expect("the stand-in starts");
    let mut driver = browser
        .attach(Duration::from_secs(5))
        .expect("the driver attaches to the page");
    driver.windows().expect("the last command it takes");
    // More than a pipe holds, so its write goes on for as long as nobody reads.
    let long = Target::Locator(Locator::named("x".repeat(1_000_000)));
    let tapped = driver.call::<method::ElementTap>(TapParams::new(long));
    assert!(
        matches!(&tapped, Err(error) if error.may_have_run()),
        "{tapped:?}"
    );
    let started = Instant::now();
    let gone = driver.windows();
    assert!(
        matches!(&gone, Err(Error::Gone { message, .. }) if message.contains("stopped reading")),
        "{gone:?}"
    );
    drop(driver);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_page_that_sends_more_lines_than_the_driver_reads_breaks_its_connection() {
    let flood: Vec<Value> = (0..=PAGE_ROOM)
        .map(|frame| json!({ "event": "window.frame", "params": { "window": WINDOW, "frame": frame, "presented": true } }))
        .collect();
    let mut first = true;
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        Box::new(move |_, _| {
            if std::mem::take(&mut first) {
                return Reply::ResultThenLines {
                    result: json!({ "windows": [WINDOW] }),
                    lines: flood.clone(),
                    then: flui_driver::testing::AfterLines::Serve,
                };
            }
            Reply::Result(json!({ "windows": [WINDOW] }))
        }),
        playing(),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    driver.windows().expect("the answer came before the flood");
    // Give the session's thread time to hand the flood over.
    hold_for(Duration::from_millis(500));
    let broken = driver.windows();
    assert!(
        matches!(&broken, Err(Error::Gone { message, .. }) if message.contains(&format!("more than {PAGE_ROOM} lines"))),
        "{broken:?}"
    );
}

/// A page's app hands its pixels over as one more message behind the answer, and the driver reads
/// them as it does from a socket. Fails if the page's payload is taken for a line.
#[test]
fn a_pages_own_capture_is_the_message_behind_its_answer() {
    let rows = [[10, 20, 30, 255], [0, 0, 0, 0]].concat();
    let drawn = rows.clone();
    let mut agent = page_agent();
    let mut browser = ScriptedBrowser::start(
        &[
            method::WindowList::NAME,
            method::WindowPlacement::NAME,
            method::WindowScreenshot::NAME,
        ],
        Box::new(move |name, params| match name {
            "window.screenshot" => Reply::Screenshot(Screenshot::new(
                CaptureSource::Presented,
                2,
                1,
                1.0,
                Pixels::rgba8(drawn.clone()),
            )),
            _ => agent(name, params),
        }),
        playing(),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    for _ in 0..2 {
        let capture = driver
            .main_window()
            .expect("the page's window")
            .capture(CaptureSource::Presented)
            .expect("the app's own capture");
        assert_eq!(capture.image().rgba(), rows);
        assert_eq!(capture.backend(), "app");
    }
}

#[test]
fn the_app_closing_its_connection_ends_the_conversation() {
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        Box::new(|_, _| Reply::ResultThenClose(json!({ "windows": [WINDOW] }))),
        playing(),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    driver.windows().expect("the answer before the close");
    let gone = driver.windows();
    assert!(
        matches!(&gone, Err(Error::Gone { message, .. }) if message.contains("closed the connection")),
        "{gone:?}"
    );
}

#[test]
fn a_wrong_token_is_refused_at_the_hello() {
    // The page of another launch.
    let mut agent = page_agent();
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        Box::new(move |name, params| agent(name, params)),
        Box::new(|method, params| {
            if is_call_of("this.send(line)", method, params) {
                return BrowserReply::EventsFirst(vec![(
                    "Runtime.bindingCalled",
                    json!({ "name": "__flui_driver_report", "payload": "", "executionContextId": 1 }),
                )]);
            }
            BrowserReply::Played
        }),
    )
    .expect("the stand-in starts");
    let refused = browser.attach(Duration::from_secs(5));
    assert!(
        matches!(&refused, Err(Error::Protocol { message, .. }) if message.contains("the token is wrong")),
        "{refused:?}"
    );
}

/// What another document of the tab reports is not the app's: only the app's own context counts.
#[test]
fn a_line_from_another_context_is_not_the_apps() {
    let foreign = |name: &str, context: u64| {
        (
            "Runtime.bindingCalled",
            json!({ "name": name, "payload": "", "executionContextId": context }),
        )
    };
    let mut browser = browser_of(Box::new(move |method, params| {
        if is_call_of("this.send(line)", method, params) {
            return BrowserReply::EventsFirst(vec![
                foreign("__flui_driver_report", 7),
                foreign("another", 1),
            ]);
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    assert_eq!(driver.windows().expect("the app answers"), [window()]);
}

/// The app is the default world of the tab's top frame at its origin: what else the tab makes a context for
/// is not, and neither is another tab.
#[test]
fn a_context_or_a_tab_beside_the_apps_changes_nothing() {
    let made = |frame: &str, is_default: bool| {
        (
            "Runtime.executionContextCreated",
            json!({ "context": {
                "id": 9,
                "origin": "http://127.0.0.1:1",
                "name": "",
                "auxData": { "isDefault": is_default, "type": "default", "frameId": frame },
            } }),
        )
    };
    let closed = |tab: &str| {
        (
            "Target.detachedFromTarget",
            json!({ "sessionId": tab, "targetId": "tab" }),
        )
    };
    for (event, ended) in [
        (made("frame-2", true), None),
        (made("frame-1", false), None),
        (closed("tab-session-2"), None),
        (closed("tab-session-1"), Some("the page's tab closed")),
        (made("frame-1", true), Some("loaded again")),
    ] {
        // The page's first line is the hello.
        let mut lines = 0;
        let sent = event.clone();
        let mut browser = browser_of(Box::new(move |method, params| {
            lines += u32::from(is_call_of("this.send(line)", method, params));
            if lines == 2 {
                lines += 1;
                return BrowserReply::EventsFirst(vec![sent.clone()]);
            }
            BrowserReply::Played
        }));
        let mut driver = attach(&mut browser);
        let answer = driver.windows();
        match ended {
            None => assert_eq!(answer.expect("the app answers"), [window()], "{event:?}"),
            Some(why) => assert!(
                matches!(&answer, Err(Error::Gone { message, .. }) if message.contains(why)),
                "{event:?}: {answer:?}"
            ),
        }
    }
}

/// A page that loads itself again as it is connected to is connected to once more; one that crashed is told of.
#[test]
fn a_page_replaced_as_it_is_connected_to_is_asked_again() {
    let made = json!({ "context": {
        "id": 1,
        "origin": "http://127.0.0.1:1",
        "name": "",
        "auxData": { "isDefault": true, "type": "default", "frameId": "frame-1" },
    } });
    let replaced = vec![
        ("Runtime.executionContextsCleared", json!({})),
        ("Runtime.executionContextCreated", made),
    ];
    let crashed = vec![("Inspector.targetCrashed", json!({}))];
    for (events, is_connected) in [(replaced, true), (crashed, false)] {
        let mut events = Some(events);
        let mut browser = browser_of(Box::new(move |method, params| {
            let is_connect = method == "Runtime.evaluate"
                && params["expression"]
                    .as_str()
                    .is_some_and(|expression| expression.contains("page.connect"));
            match is_connect.then(|| events.take()).flatten() {
                Some(events) => BrowserReply::Events(events),
                None => BrowserReply::Played,
            }
        }));
        let started = Instant::now();
        let attached = browser.attach(Duration::from_secs(5));
        if is_connected {
            let mut driver = attached.expect("the page is connected to");
            assert_eq!(driver.windows().expect("the app answers"), [window()]);
        } else {
            let refused = attached.expect_err("the page is gone");
            assert!(refused.to_string().contains("crashed"), "{refused}");
            assert!(started.elapsed() < Duration::from_secs(4), "at once");
        }
    }
}

/// What a sequence has left to press is meant for the document it began in, not for the one that took its
/// place while no input was on its way.
#[test]
fn a_sequence_is_not_carried_into_the_next_document() {
    let mut browser = browser_of(Box::new(|method, params| {
        if method.starts_with("Input.") && params["key"] == "Control" {
            return BrowserReply::EventsAfter(ScriptedBrowser::reloaded());
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    let ended = driver
        .window(window())
        .perform(ActionSequence::new(vec![InputSource::Keys {
            id: "keys".into(),
            actions: vec![
                KeyAction::Down {
                    key: "Control".into(),
                },
                KeyAction::Pause { duration_ms: 500 },
                KeyAction::Down { key: "a".into() },
            ],
        }]));
    assert!(
        matches!(&ended, Err(Error::PartlySent { first, .. }) if first.to_string().contains("loaded again")),
        "{ended:?}"
    );
    assert_eq!(input_of(&browser), ["rawKeyDown"]);
}

/// A dialog would block the page with nobody there to close it.
#[test]
fn a_dialog_the_page_opens_is_dismissed() {
    let mut browser = browser_of(Box::new(|method, params| {
        if is_call_of("this.send(line)", method, params) {
            return BrowserReply::EventsFirst(vec![(
                "Page.javascriptDialogOpening",
                json!({ "message": "sure?", "type": "alert" }),
            )]);
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    driver.windows().expect("the page answers");
    assert_eq!(
        browser.log().of("Page.handleJavaScriptDialog").first(),
        Some(&json!({ "accept": false }))
    );
}

/// The canvas is captured where it is in the document, however far that is scrolled.
#[test]
fn the_canvas_is_captured_clipped_to_itself() {
    let pixels = base64(&png(2, 2, png::ColorType::Rgba, &[255; 16]));
    let mut browser = browser_of(Box::new(move |method, params| {
        if method == "Page.captureScreenshot" {
            return BrowserReply::Result(json!({ "data": pixels }));
        }
        if is_lookup(method, params) {
            let scrolled = json!([5.0, 24.0, 800.0, 600.0, 1.0, 10.0, 300.0]);
            return BrowserReply::Result(ScriptedBrowser::value(&scrolled));
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    let capture = driver
        .window(window())
        .capture(CaptureSource::Os)
        .expect("the canvas's capture");
    let capture = capture.image();
    assert_eq!((capture.width(), capture.height()), (2, 2));
    assert_eq!(capture.pixel(1, 1), Some([255; 4]));
    assert_eq!(
        browser.log().of("Page.captureScreenshot")[0]["clip"],
        json!({ "x": 15.0, "y": 324.0, "width": 800.0, "height": 600.0, "scale": 1 })
    );
}

#[test]
fn a_canvas_of_another_size_or_ratio_is_refused_before_any_input() {
    for canvas in [
        ScriptedBrowser::canvas(0.0, 0.0, 640.0, 480.0, 1.0),
        ScriptedBrowser::canvas(0.0, 0.0, 800.0, 600.0, 2.0),
        ScriptedBrowser::value(&Value::Null),
    ] {
        let mut browser = browser_of(Box::new(move |method, params| {
            if is_lookup(method, params) {
                return BrowserReply::Result(canvas.clone());
            }
            BrowserReply::Played
        }));
        let mut driver = attach(&mut browser);
        let refused = driver
            .window(window())
            .perform(press(LogicalPoint::new(10.0, 10.0)));
        assert!(
            matches!(
                refused,
                Err(Error::InvalidArgument { .. } | Error::NotSupported { .. })
            ),
            "{refused:?}"
        );
        assert!(browser.log().input().is_empty(), "nothing was sent");
    }
}

/// A canvas laid out in fractions of a pixel, or at a ratio the OS rounded, is still the window.
#[test]
fn a_canvas_within_a_pixel_and_a_rounded_ratio_is_the_window() {
    let mut browser = browser_of(Box::new(|method, params| {
        if is_lookup(method, params) {
            return BrowserReply::Result(ScriptedBrowser::canvas(0.0, 0.0, 800.75, 599.25, 1.0005));
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    driver
        .window(window())
        .perform(press(LogicalPoint::new(10.0, 10.0)))
        .expect("the canvas is the window");
    assert_eq!(input_of(&browser).len(), 4);
}

/// What the lane holds follows what it pressed and released, button by button and key by key:
/// a refused release names exactly what is still down.
#[test]
fn a_refused_release_names_the_buttons_and_keys_still_down() {
    let is_releasing = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&is_releasing);
    let mut browser = browser_of(Box::new(move |_, params| {
        // The sequence lets go of one button and one key itself.
        let is_release = matches!(params["type"].as_str(), Some("keyUp" | "mouseReleased"));
        if is_release && counted.fetch_add(1, Ordering::SeqCst) >= 2 {
            return BrowserReply::Error("refused".into());
        }
        BrowserReply::Played
    }));
    let mut driver = attach(&mut browser);
    let sequence = ActionSequence::new(vec![
        InputSource::Pointer {
            id: "scenario.mouse".into(),
            device: PointerDevice::Mouse,
            actions: vec![
                PointerAction::Move {
                    to: LogicalPoint::new(10.0, 10.0),
                    duration_ms: 0,
                    pressure: None,
                },
                PointerAction::Down {
                    button: PointerButton::Secondary,
                    pressure: None,
                },
                PointerAction::Down {
                    button: PointerButton::Primary,
                    pressure: None,
                },
                PointerAction::Up {
                    button: PointerButton::Primary,
                },
            ],
        },
        InputSource::Keys {
            id: "keys".into(),
            actions: vec![
                KeyAction::Down { key: "a".into() },
                KeyAction::Up { key: "a".into() },
                KeyAction::Down {
                    key: "Shift".into(),
                },
            ],
        },
    ]);
    let refused = driver.window(window()).perform(sequence);
    match release_failure(&refused) {
        Some(Error::ReleaseFailed { held, .. }) => assert_eq!(
            held,
            &["Shift".to_owned(), "scenario.mouse secondary".to_owned()]
        ),
        other => panic!("the release names what is still down: {other:?}"),
    }
}

/// The driver leaving closes the page's connection and lets go of its handle.
#[test]
fn a_driver_that_leaves_closes_the_pages_connection() {
    let mut browser = browser_of(playing());
    let driver = attach(&mut browser);
    drop(driver);
    let log = browser.log();
    assert!(
        log.of("Runtime.callFunctionOn").iter().any(|params| {
            is_call_of("this.close()", "Runtime.callFunctionOn", params)
                && params["objectId"] == "page-connection"
        }),
        "the page's connection was closed"
    );
    assert_eq!(
        log.of("Runtime.releaseObject"),
        [json!({ "objectId": "page-connection" })]
    );
}

/// The app's document ending ends the conversation at once, whatever was awaited of it, and with it what was
/// held in it: a release into another document would press nothing up.
#[test]
fn a_document_that_ends_takes_the_conversation_and_what_it_held() {
    for (events, why) in [
        (ScriptedBrowser::reloaded(), "loaded again"),
        (
            vec![("Inspector.targetCrashed", json!({}))],
            "renderer crashed",
        ),
        (
            vec![("Inspector.detached", json!({ "reason": "target_closed" }))],
            "tab was detached",
        ),
    ] {
        let mut browser = browser_of(Box::new(move |_, params| {
            // Control is down by then, and the crash leaves the key without an answer.
            if params["key"] == "a" {
                return BrowserReply::Events(events.clone());
            }
            BrowserReply::Played
        }));
        let mut driver = attach(&mut browser);
        let started = Instant::now();
        let ended = driver
            .window(window())
            .perform(ActionSequence::new(vec![InputSource::Keys {
                id: "keys".into(),
                actions: vec![
                    KeyAction::Down {
                        key: "Control".into(),
                    },
                    KeyAction::Down { key: "a".into() },
                ],
            }]));
        assert!(
            matches!(&ended, Err(Error::PartlySent { first, .. }) if first.to_string().contains(why)),
            "{ended:?}"
        );
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "nobody waited an answer out: {:?}",
            started.elapsed()
        );
        assert_eq!(input_of(&browser), ["rawKeyDown", "rawKeyDown"]);
        let gone = driver.windows();
        assert!(
            matches!(&gone, Err(Error::Gone { message, .. }) if message.contains(why)),
            "{gone:?}"
        );
    }
}

/// A text the browser never answers may have left keys down: each is let go of, and named as possibly held
/// when the browser refuses that, and the call still says it may have run.
#[test]
fn an_unanswered_text_is_released_and_named_as_possibly_held() {
    let mut browser = browser_of(Box::new(|_, params| match params["type"].as_str() {
        Some("keyDown") => BrowserReply::Silent,
        Some("keyUp") => BrowserReply::Error("refused".into()),
        _ => BrowserReply::Played,
    }));
    let mut driver = attach(&mut browser);
    let refused = driver
        .window(window())
        .perform(ActionSequence::new(vec![InputSource::Text {
            text: "hi".into(),
        }]));
    match &refused {
        Err(error @ Error::ReleaseFailed { held, .. }) => {
            assert_eq!(held, &vec!["possibly a key typing the text".to_owned(); 2]);
            assert!(
                error.may_have_run(),
                "the unanswered text may have run: {error:?}"
            );
        }
        other => panic!("the text's keys are possibly held: {other:?}"),
    }
}

/// A long text goes out in the order it is typed, more of it at once than may wait for answers.
#[test]
fn a_long_text_is_typed_in_order() {
    let mut browser = browser_of(playing());
    let mut driver = attach(&mut browser);
    let text: String = "typed in order. ".repeat(20);
    driver
        .window(window())
        .perform(ActionSequence::new(vec![InputSource::Text {
            text: text.clone(),
        }]))
        .expect("the text goes out");
    let typed: String = browser
        .log()
        .input()
        .iter()
        .filter_map(|(_, params)| params["text"].as_str())
        .collect();
    assert_eq!(typed, text);
}

/// A release that fails keeps what the failure before it said: the input the user interrupted is
/// still cannot-verify.
#[test]
fn a_failed_release_keeps_the_verdict_of_what_stopped_the_input() {
    use flui_driver::coordinates::DevicePoint;
    use flui_driver::lane::send_guarded;
    use flui_driver::protocol::report::Check;
    use flui_driver::protocol::{report::Outcome, verdict::Verdict};
    use flui_driver::testing::ScriptedLane;

    let (lane, _log) = ScriptedLane::new(Isolation::Xvfb);
    let mut lane = lane
        .foreign_input_after(1, "a mouse move")
        .failing_releases(1);
    let events = [
        OsEvent::KeyDown("Control".into()),
        OsEvent::PointerMove {
            pointer: "m".into(),
            device: PointerDevice::Mouse,
            to: DevicePoint::new(1, 1),
        },
    ];
    let interrupted = send_guarded(&mut lane, &events);
    assert!(
        matches!(&interrupted, Err(Error::ReleaseFailed { held, .. }) if held == &["Control".to_owned()]),
        "{interrupted:?}"
    );
    assert!(
        interrupted.as_ref().is_err_and(Error::is_cannot_verify),
        "the interruption stays cannot-verify: {interrupted:?}"
    );
    let check = Check::from_result("interrupted", &interrupted);
    assert!(
        matches!(check.outcome, Outcome::CannotVerify { .. }),
        "{check:?}"
    );
    assert_eq!(check.outcome.verdict(), Verdict::CannotVerify);
}

/// A composition for a lane that does not compose is refused before the desktop is locked or the
/// run announced.
#[test]
fn a_composition_for_a_lane_that_does_not_compose_is_refused_before_the_lock() {
    use flui_driver::testing::ScriptedLane;

    let mut browser =
        ScriptedBrowser::start(&METHODS, page_agent(), playing()).expect("the stand-in starts");
    let dir = tempfile::tempdir().expect("a temporary directory");
    let lock = dir.path().join("os-input.lock");
    let (lane, log) = ScriptedLane::new(Isolation::Xvfb);
    let mut driver = attach(&mut browser)
        .with_os_input_lock(&lock)
        .with_lane(lane)
        .expect("the scripted lane takes over");
    let refused = driver
        .window(window())
        .perform(ActionSequence::new(vec![InputSource::Ime {
            actions: vec![ImeAction::Commit {
                text: "日本".into(),
            }],
        }]));
    assert!(
        matches!(&refused, Err(Error::NotSupported { capability: Some(capability), .. }) if capability == "os_ime_composition"),
        "{refused:?}"
    );
    assert!(!lock.exists(), "the desktop was not locked");
    assert!(
        driver.take_announcements().is_empty(),
        "nothing was announced"
    );
    assert!(log.sent().is_empty(), "nothing was sent");
}

/// A browser that stops answering costs the driver's leaving one bounded wait, not a command
/// timeout for each of its two commands.
#[test]
fn closing_the_pages_connection_is_bounded_when_the_browser_stops_answering() {
    let mut browser = ScriptedBrowser::start(
        &METHODS,
        page_agent(),
        Box::new(|method, params| {
            let closing = is_call_of("this.close()", method, params);
            if closing || method == "Runtime.releaseObject" {
                return BrowserReply::Silent;
            }
            BrowserReply::Played
        }),
    )
    .expect("the stand-in starts");
    let driver = attach(&mut browser);
    let started = Instant::now();
    drop(driver);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the driver left in {:?}",
        started.elapsed()
    );
}

/// A trace of a page session names the Chrome lane, the headless browser its input lands in and
/// the exact positions the lane reproduces, and holds the OS input as one of its commands, as a
/// trace through any other lane does.
#[test]
fn a_trace_of_a_page_session_names_the_chrome_lane_and_holds_its_input() {
    use flui_driver::protocol::report::Report;
    use flui_driver::trace::{Positions, Trace, TraceOptions};

    let mut browser =
        ScriptedBrowser::start(&METHODS, page_agent(), playing()).expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = root.path().join("page.flui-trace");
    driver
        .start_trace(TraceOptions::new(&dir))
        .expect("the trace starts");
    let mut report = Report::new();
    report
        .check("a press", || {
            driver
                .window(window())
                .perform(press(LogicalPoint::new(100.0, 50.0)))
        })
        .expect("the press goes through the lane");
    driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    let trace = Trace::open(&dir).expect("the trace reads back");
    assert!(trace.is_complete());
    let header = trace.header();
    assert_eq!(header.target.lane.as_deref(), Some("chrome"));
    assert_eq!(header.target.kind, "attached");
    assert_eq!(header.isolation, Isolation::HeadlessBrowser);
    assert_eq!(header.fidelity.positions, Positions::Exact);
    let rows = std::fs::read_to_string(dir.join("trace.jsonl")).expect("the trace's rows");
    assert!(
        rows.lines()
            .any(|row| row.contains("input.perform_actions")),
        "the OS input is a command of the trace: {rows}"
    );
}

/// A page journals its backend as a native host does (ADR-0390): its agent lists the `native`
/// layer, so a trace of its session asks for both layers and writes each native stream the page
/// sends beside the input, read back through the protocol's schema: the application's notices,
/// the window's input method events and snapshots, and the reads of the preferences and the
/// displays, each stream's header naming the `web` backend.
#[test]
fn a_trace_of_a_page_session_holds_the_pages_native_layer() {
    use flui_driver::protocol::native_recording::{Backend, Row as NativeRow, Stream};
    use flui_driver::protocol::record::RecordLayer;
    use flui_driver::protocol::report::Report;
    use flui_driver::protocol::session::Capabilities;
    use flui_driver::testing::AfterLines;
    use flui_driver::trace::{Trace, TraceOptions};

    let parsed = |text: &str| serde_json::from_str::<Value>(text).expect("a JSON line");
    let native = |stream: u64, line: &str| {
        json!({
            "event": "recording.native_line",
            "params": { "recording": 1, "window": WINDOW, "stream": stream, "line": parsed(line) },
        })
    };
    let header = |stream: &str| {
        format!(r#"{{"header":{{"flui_native_recording":4,"backend":"web","stream":"{stream}"}}}}"#)
    };
    let lines = vec![
        native(0, &header("app")),
        native(0, r#"{"row":{"row":"notice","notice":"sleep"}}"#),
        native(0, r#"{"row":{"row":"reopen"}}"#),
        native(1, &header("window")),
        native(1, r#"{"row":{"row":"ime","ime":{"event":"enabled"}}}"#),
        native(
            1,
            r#"{"row":{"row":"ime","ime":{"event":{"commit":"日本"}}}}"#,
        ),
        native(2, &header("platform")),
        native(
            2,
            r#"{"row":{"row":"preferences","read":{"observed":{"motion":"reduce","text_weight":"bold","gestures":{},"wheel_vertical":"page"}}}}"#,
        ),
        native(
            2,
            r#"{"row":{"row":"displays","read":{"observed":{"revision":1,"displays":[{"label":1,"name":"Screen","origin":[0,0],"extent":[1280.0,800.0],"usable":[0.0,0.0,1280.0,800.0],"scale_factor":2.0,"primary":true,"color":{"known":{"gamut":"srgb","dynamic_range":"standard","headroom":{"multiple":1.0}}}}]}}}}"#,
        ),
        native(3, &header("window_state")),
        native(
            3,
            r#"{"row":{"row":"state","state":{"revision":0,"outer":{"size":[800.0,600.0]},"content_size":[800.0,600.0],"mode":"normal","visible":true,"occluded":false,"focused":true,"constraints":{},"resizable":true,"frame":"system","metrics":{"physical":[1600,1200],"scale":2.0},"appearance":"light","safe_area":[0.0,0.0,0.0,0.0],"execution":"running","hovered":false,"active":true,"capabilities":{"sets_title":"native","sets_position":"native","sets_size":"native","sets_constraints":"native","sets_resizable":"native","sets_frame":"native","app_title_bar":"native","minimizes":"native","maximizes":"native","enters_fullscreen":"native","hides":"native","shows":"native","activates":"native","closes":"native","material":"native","reports_presentation":"native","observes_position":"native","observes_minimized":"native","places_at_open":"native","frame_rate_hint":"native"}}}}"#,
        ),
    ];
    let mut capabilities = Capabilities::default();
    capabilities.methods = METHODS
        .iter()
        .copied()
        .chain([method::RecordingStart::NAME, method::RecordingStop::NAME])
        .map(str::to_owned)
        .collect();
    capabilities.record = vec![RecordLayer::Input, RecordLayer::Native];
    let mut page = page_agent();
    let mut asked_native = false;
    let mut browser = ScriptedBrowser::start_with(
        capabilities,
        Box::new(move |name, params| match name {
            "recording.start" => {
                asked_native = params["layers"] == json!(["input", "native"]);
                Reply::ResultThenLines {
                    result: json!({
                        "recording": 1,
                        "window": WINDOW,
                        "header": { "flui_recording": 7, "clock": "monotonic", "windows": [{ "window": 1, "scale_factor": 1.0 }] },
                    }),
                    lines: lines.clone(),
                    then: AfterLines::Serve,
                }
            }
            // The page's agent sends the recording's `end` row before it answers the stop, as
            // every agent does (ADR-0288 §11).
            "recording.stop" => Reply::LinesThenResult {
                lines: vec![json!({
                    "event": "recording.row",
                    "params": { "recording": 1, "window": WINDOW, "row": { "end": { "lost_rows": 0 } } },
                })],
                result: json!({ "rows": 1, "lost_rows": 0, "native_lost_rows": 0, "complete": asked_native }),
            },
            _ => page(name, params),
        }),
        playing(),
    )
    .expect("the stand-in starts");
    let mut driver = attach(&mut browser);
    let root = tempfile::tempdir().expect("a temporary directory");
    let dir = root.path().join("page-native.flui-trace");
    driver
        .start_trace(TraceOptions::new(&dir))
        .expect("the trace starts");
    let mut report = Report::new();
    report
        .check("a press", || {
            driver
                .window(window())
                .perform(press(LogicalPoint::new(100.0, 50.0)))
        })
        .expect("the press goes through the lane");
    let summary = driver
        .finish_trace(&mut report)
        .expect("the trace finishes");
    assert!(
        summary.recording.is_some_and(|stopped| stopped.complete),
        "recording.start asked the page for the input and native layers"
    );
    assert_eq!(summary.native.len(), 4, "{:?}", summary.native);

    let trace = Trace::open(&dir).expect("the trace reads back");
    assert_eq!(
        trace.header().layers,
        [RecordLayer::Input, RecordLayer::Native]
    );
    let native = trace
        .native_recordings()
        .expect("the native layer reads through the protocol");
    let streams: Vec<(Backend, Stream, Vec<&NativeRow>)> = native
        .iter()
        .map(|recording| {
            (
                recording.header.backend,
                recording.header.stream,
                recording.rows().collect(),
            )
        })
        .collect();
    assert!(
        streams
            .iter()
            .all(|(backend, _, _)| *backend == Backend::Web),
        "{streams:?}"
    );
    let rows_of = |stream: Stream| -> Vec<&NativeRow> {
        let Some((_, _, rows)) = streams.iter().find(|(_, found, _)| *found == stream) else {
            panic!("the trace holds the page's {stream:?} stream: {streams:?}");
        };
        rows.clone()
    };
    assert!(
        matches!(
            rows_of(Stream::App).as_slice(),
            [NativeRow::Notice { .. }, NativeRow::Reopen]
        ),
        "the lifecycle the page reported: {streams:?}"
    );
    assert!(
        matches!(
            rows_of(Stream::Window).as_slice(),
            [NativeRow::Ime { .. }, NativeRow::Ime { .. }]
        ),
        "the input method's composition: {streams:?}"
    );
    assert!(
        matches!(
            rows_of(Stream::Platform).as_slice(),
            [NativeRow::Preferences { .. }, NativeRow::Displays { .. }]
        ),
        "the reads of the preferences and the displays: {streams:?}"
    );
    assert!(
        matches!(
            rows_of(Stream::WindowState).as_slice(),
            [NativeRow::State { .. }]
        ),
        "the window's snapshot: {streams:?}"
    );
}
