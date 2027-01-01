//! The Chrome lane in a real headless Chrome, which no window of reaches the desktop.
//!
//! - The `web-input` scenario on a page: `FLUI_WEB_INPUT_BUNDLE` names the directory `flui build web`
//!   made of the root's `examples/scenario_page.rs`, which shows [`Controls`](super::apps::Controls), opened by
//!   `Driver::launch`.
//! - Each rule of Chrome the lane rests on, on a page of a few lines that tells what it heard: a table of
//!   commands (`chrome_lane`) shows what the lane sends, and this what a page makes of it.
//!
//! A host without Chrome, or without the build, reports `cannot_verify`, never a pass (R33), and the
//! test ends as `flui_foundation::testing::capability` says.

use crate::hold::hold_for;
use flui_driver::coordinates::DevicePoint;
use flui_driver::lane::{Lane, send_guarded};
use flui_driver::protocol::geometry::LogicalSize;
use flui_driver::protocol::input::{ImeAction, PointerButton, PointerDevice};
use flui_driver::protocol::report::Report;
use flui_driver::protocol::session::Placement;
use flui_driver::protocol::verdict::Verdict;
use flui_driver::steps::OsEvent;
use flui_driver::testing::chrome::ChromePage;
use flui_driver::{Artifact, Driver, InputPath, InputPolicy, Launch};
use flui_foundation::testing::capability::Capability;
use flui_foundation::testing::eventually;
use serde_json::{Value, json};

use crate::scenarios;

/// Reports that `name` did not run here for want of `lacks`.
fn not_run(lacks: Capability, name: &str, why: String) {
    lacks.missing(format!("{name}: {why}"));
    let mut report = Report::new();
    report.not_run(name, why);
    assert_eq!(report.verdict(), Verdict::CannotVerify);
}

#[test]
fn the_web_input_scenario_runs_in_headless_chrome() {
    let Some(bundle) = std::env::var_os("FLUI_WEB_INPUT_BUNDLE") else {
        return not_run(
            Capability::WebBuild,
            "web-input",
            "no web build of the scenario app: set FLUI_WEB_INPUT_BUNDLE".to_owned(),
        );
    };
    let launched = Driver::launch(
        Launch::artifact(Artifact::WasmBundle(bundle.into()))
            .viewport(scenarios::WINDOW.0, scenarios::WINDOW.1),
    );
    let mut driver = match launched {
        Ok(driver) => driver.with_input_policy(InputPolicy::require(InputPath::Os)),
        Err(error) if error.is_cannot_verify() => {
            return not_run(Capability::Chrome, "web-input", error.to_string());
        }
        Err(error) => panic!("the web build did not start in headless Chrome: {error}"),
    };
    let first_frame = std::time::Duration::from_secs(30);
    flui_driver::testing::wait_for_committed_window(&mut driver, first_frame)
        .expect("the app shows its window");
    let mut report = Report::new();
    driver.run_scenario(&mut report, "web-input", scenarios::web_input);
    assert_eq!(report.lane(), Some("chrome"));
    assert_eq!(report.verdict(), Verdict::Pass, "{:#?}", report.checks());
}

/// A field over a canvas, 100 CSS pixels down a document that scrolls, whose pixels each differ from their
/// neighbours', and what the page heard.
const PAGE: &str = r#"<!doctype html><meta charset="utf-8">
<style>body { margin: 0; height: 3000px } canvas, textarea { position: absolute; left: 0; top: 100px }
canvas { width: 400px; height: 300px; touch-action: none } textarea { width: 100px; height: 50px }</style>
<canvas id="flui-canvas" width="400" height="300"></canvas><textarea></textarea>
<script>
const canvas = document.querySelector('canvas');
const drawn = canvas.getContext('2d');
drawn.fillStyle = 'rgb(1, 2, 3)'; drawn.fillRect(0, 0, 400, 300);
drawn.fillStyle = 'rgb(200, 100, 50)'; drawn.fillRect(300, 200, 1, 1);
globalThis.heard = [];
const say = (...what) => heard.push(what.join(' '));
for (const kind of ['pointerdown', 'pointerup', 'pointercancel']) {
    addEventListener(kind, (e) => say(kind, e.pointerType, e.clientX, e.clientY - 100, e.buttons, e.isTrusted));
}
for (const kind of ['dblclick', 'wheel']) { addEventListener(kind, (e) => say(kind, e.deltaY ?? e.detail)); }
for (const kind of ['keydown', 'keyup']) {
    addEventListener(kind, (e) => say(kind, e.key, e.code, e.repeat, e.isTrusted));
}
for (const kind of ['compositionstart', 'compositionend']) { addEventListener(kind, (e) => say(kind, e.data)); }
</script>"#;

/// The page in Chrome with the lane on it, its canvas located, and the directory it is served from; `None`, reported, where there is no Chrome.
fn opened(name: &str) -> Option<(ChromePage, impl Lane + use<>, Placement, tempfile::TempDir)> {
    let directory = tempfile::tempdir().expect("a temporary directory");
    std::fs::write(directory.path().join("index.html"), PAGE).expect("the page");
    let page = match ChromePage::open(directory.path(), (800, 600)) {
        Ok(page) => page,
        Err(error) if error.is_cannot_verify() => {
            not_run(Capability::Chrome, name, error.to_string());
            return None;
        }
        Err(error) => panic!("the page did not open: {error}"),
    };
    let mut lane = page.lane();
    let placement: Placement = serde_json::from_value(json!({
        "window": "w1",
        "size": { "width": 400.0, "height": 300.0 },
        "scale": 1.0,
        "visible": true,
        "focused": true,
    }))
    .expect("a placement");
    assert_eq!(placement.size, LogicalSize::new(400.0, 300.0));
    lane.locate_window(&placement).expect("the canvas");
    Some((page, lane, placement, directory))
}

/// What the page heard since this was asked last.
fn heard(page: &ChromePage) -> Vec<String> {
    // Chrome answers a wheel's command before the page hears it, a frame later.
    const HEARD: &str = "async () => {
        for (let frame = 0; frame < 2; frame += 1) { await new Promise(requestAnimationFrame); }
        return heard.splice(0);
    }";
    let heard = page.call(HEARD).expect("the page tells what it heard");
    serde_json::from_value(heard).expect("a list of lines")
}

fn at(x: i32, y: i32) -> DevicePoint {
    // The canvas is 100 pixels down.
    DevicePoint::new(x, y + 100)
}

fn down(pointer: &str, device: PointerDevice, at: DevicePoint) -> OsEvent {
    OsEvent::PointerDown {
        pointer: pointer.into(),
        device,
        button: PointerButton::Primary,
        at,
    }
}

fn up(pointer: &str, device: PointerDevice, at: DevicePoint) -> OsEvent {
    OsEvent::PointerUp {
        pointer: pointer.into(),
        device,
        button: PointerButton::Primary,
        at,
    }
}

fn key(name: &str) -> OsEvent {
    OsEvent::KeyDown(name.into())
}

/// The page hears what a person's devices would have made, and what is left down goes up at the end.
#[test]
fn a_page_hears_the_events_of_a_persons_devices() {
    use PointerDevice::{Mouse, Pen, Touch};

    let Some((page, mut lane, _, _served)) = opened("devices") else {
        return;
    };
    let click = || [down("m", Mouse, at(200, 200)), up("m", Mouse, at(200, 200))];
    let rows: [(&str, Vec<OsEvent>, &[&str]); 7] = [
        (
            "a double click",
            [click(), click()].concat(),
            &[
                "pointerdown mouse 200 200 1 true",
                "pointerup mouse 200 200 0 true",
                "pointerdown mouse 200 200 1 true",
                "pointerup mouse 200 200 0 true",
                "dblclick 2",
            ],
        ),
        (
            "two clicks far apart in the sequence",
            [
                &click()[..],
                &[OsEvent::Pause(std::time::Duration::from_millis(501))],
                &click()[..],
            ]
            .concat(),
            &[
                "pointerdown mouse 200 200 1 true",
                "pointerup mouse 200 200 0 true",
                "pointerdown mouse 200 200 1 true",
                "pointerup mouse 200 200 0 true",
            ],
        ),
        (
            "a pen left down",
            vec![down("p", Pen, at(210, 200))],
            &[
                "pointerdown pen 210 200 1 true",
                "pointerup pen 210 200 0 true",
            ],
        ),
        (
            "two contacts, one lifted and one left down",
            vec![
                down("t", Touch, at(220, 200)),
                down("u", Touch, at(300, 200)),
                up("t", Touch, at(220, 200)),
            ],
            &[
                "pointerdown touch 220 200 1 true",
                "pointerdown touch 300 200 1 true",
                "pointerup touch 220 200 0 true",
                "pointercancel touch 300 200 0 true",
            ],
        ),
        (
            "a key held until it repeats, under Control",
            vec![key("Control"), key("c"), key("c")],
            &[
                "keydown Control ControlLeft false true",
                "keydown c KeyC false true",
                "keydown c KeyC true true",
                "keyup c KeyC false true",
                "keyup Control ControlLeft false true",
            ],
        ),
        (
            "a digit under Shift",
            vec![key("Shift"), key("1")],
            &[
                "keydown Shift ShiftLeft false true",
                "keydown ! Digit1 false true",
                "keyup ! Digit1 false true",
                "keyup Shift ShiftLeft false true",
            ],
        ),
        (
            "a wheel",
            vec![OsEvent::Scroll {
                at: at(200, 200),
                delta_x: 0,
                delta_y: 40,
            }],
            &["wheel 40"],
        ),
    ];
    for (what, events, expected) in rows {
        send_guarded(&mut lane, &events).expect(what);
        assert_eq!(heard(&page), expected, "{what}");
    }
}

/// A page that draws to its canvas by WebGPU, as FLUI does, keeps its device from frame to frame, on a Linux
/// host with no GPU but Mesa's driver too. On Windows without a GPU it loses it
/// (`docs/gaps.md#a-page-in-chrome-loses-its-webgpu-device-on-windows-without-a-gpu`).
#[test]
#[cfg(not(windows))]
fn a_page_drawing_by_webgpu_keeps_its_device() {
    const DRAW: &str = "async () => {
        const canvas = document.createElement('canvas');
        document.body.append(canvas);
        const adapter = await navigator.gpu.requestAdapter();
        const device = await adapter.requestDevice();
        let lost = null;
        device.lost.then((info) => { lost = info.message; });
        const context = canvas.getContext('webgpu');
        context.configure({ device, format: 'rgba8unorm', alphaMode: 'premultiplied' });
        let frames = 0;
        while (frames < 10 && lost === null) {
            const encoder = device.createCommandEncoder();
            const view = context.getCurrentTexture().createView();
            encoder.beginRenderPass({
                colorAttachments: [{ view, loadOp: 'clear', storeOp: 'store' }],
            }).end();
            device.queue.submit([encoder.finish()]);
            await device.queue.onSubmittedWorkDone().catch(() => {});
            await new Promise(requestAnimationFrame);
            frames += 1;
        }
        return { frames, lost };
    }";
    let Some((page, _lane, _, _served)) = opened("webgpu") else {
        return;
    };
    let drawn = page.call(DRAW).expect("the page draws");
    assert_eq!(drawn, json!({ "frames": 10, "lost": null }));
}

/// A cluster of each length lands in the field as it is, and a composition left open leaves the text the
/// field has selected alone.
#[test]
fn a_field_takes_each_cluster_and_a_composition() {
    let Some((page, mut lane, _, _served)) = opened("text") else {
        return;
    };
    let value = |page: &ChromePage| {
        page.call("() => document.querySelector('textarea').value")
            .expect("the field's text")
    };
    page.call("() => { document.querySelector('textarea').focus(); }")
        .expect("the field is focused");
    let text = "aA!é\u{301}日👍🏽👨\u{200d}👩\u{200d}👧\nb";
    send_guarded(&mut lane, &[OsEvent::Text(text.into())]).expect("the text is typed");
    assert_eq!(value(&page), Value::from(text));
    heard(&page);

    let compose = |action| OsEvent::Composition(action);
    let set = |text: &str| {
        compose(ImeAction::SetComposition {
            text: text.into(),
            cursor: None,
            caret_hidden: false,
        })
    };
    let commit = compose(ImeAction::Commit {
        text: "日本".into(),
    });
    send_guarded(&mut lane, &[set("にほ"), set("にほん"), commit]).expect("it composes");
    assert_eq!(value(&page), Value::from(format!("{text}日本")));
    assert_eq!(heard(&page), ["compositionstart ", "compositionend 日本"]);
    // Left open, it is cancelled at the end, and nothing of it stays.
    send_guarded(&mut lane, &[set("に")]).expect("it composes");
    assert_eq!(value(&page), Value::from(format!("{text}日本")));
    // With all of the text selected, a cancel of nothing deletes nothing.
    page.call("() => { document.querySelector('textarea').select(); }")
        .expect("the text is selected");
    send_guarded(&mut lane, &[compose(ImeAction::Cancel)]).expect("nothing to cancel");
    assert_eq!(value(&page), Value::from(format!("{text}日本")));
}

/// The canvas's own pixels, however far the document is scrolled.
#[test]
fn a_canvas_is_captured_pixel_for_pixel_scrolled_or_not() {
    let Some((page, mut lane, placement, _served)) = opened("capture") else {
        return;
    };
    for scrolled in [0, 60] {
        page.call(&format!("() => {{ scrollTo(0, {scrolled}); }}"))
            .expect("the page scrolls");
        let image = lane.capture_window(&placement).expect("the canvas");
        assert_eq!((image.width(), image.height()), (400, 300));
        for (x, y, color) in [
            (300, 200, [200, 100, 50, 255]),
            (299, 200, [1, 2, 3, 255]),
            (300, 201, [1, 2, 3, 255]),
            (399, 299, [1, 2, 3, 255]),
        ] {
            assert_eq!(
                image.pixel(x, y),
                Some(color),
                "scrolled {scrolled}: {x}, {y}"
            );
        }
    }
}

/// A page loaded again, or crashed, holds nothing, and takes nothing of what was meant for the one before; a
/// page of another origin is not the app. A crash waits for no answer.
#[test]
fn a_page_that_goes_takes_what_was_held() {
    let Some((page, mut lane, _, _served)) = opened("reload") else {
        return;
    };
    let shift = OsEvent::KeyDown("Shift".into());
    let touch = down("finger", PointerDevice::Touch, at(10, 10));
    let letter = OsEvent::KeyDown("a".into());
    let wait_for = |what: &str, is_there: &dyn Fn() -> bool| {
        let limit = std::time::Duration::from_secs(20);
        eventually(what, limit, || is_there().then_some(()));
    };

    let events = [shift.clone(), touch.clone(), letter.clone()];
    lane.check(&events).expect("the lane takes them");
    lane.send(&shift).expect("Shift is down");
    lane.send(&touch).expect("a finger is down");
    page.call("() => { globalThis.isBefore = true; setTimeout(() => location.reload()); }")
        .expect("the page loads itself again");
    wait_for("the page comes back", &|| {
        let is_new = "() => document.readyState === 'complete' && !globalThis.isBefore";
        page.call(is_new).is_ok_and(|is_new| is_new == true)
    });
    lane.send(&OsEvent::KeyUp("Shift".into()))
        .expect("Shift went with the page before");
    let refused = lane.send(&letter).expect_err("it was for the page before");
    assert!(refused.to_string().contains("loaded again"), "{refused}");
    lane.release_all().expect("nothing is held in the new page");
    assert_eq!(heard(&page), Vec::<String>::new());
    let tap = [
        touch.clone(),
        up("finger", PointerDevice::Touch, at(10, 10)),
    ];
    send_guarded(&mut lane, &tap).expect("the new page takes a finger");
    send_guarded(&mut lane, &[key("a")]).expect("the new page takes a key");
    assert_eq!(
        heard(&page),
        [
            "pointerdown touch 10 10 1 true",
            "pointerup touch 10 10 0 true",
            "keydown a KeyA false true",
            "keyup a KeyA false true"
        ]
    );

    // Another origin's page is not the app, nor hears of what is let go of; the app's next one is free of it.
    let href = page.call("() => location.href").expect("where the page is");
    lane.send(&touch).expect("a finger is down");
    page.call("() => { setTimeout(() => { location.hostname = 'localhost'; }); }")
        .expect("the page leaves for another origin");
    wait_for("a page of another origin is not taken for the app", &|| {
        page.call("() => 1").is_err()
    });
    hold_for(std::time::Duration::from_millis(300));
    page.call("() => 1").expect_err("it is not the app");
    lane.release_all().expect("nothing of the app is there");
    lane.check(&tap).expect("the lane takes them");
    let refused = lane.send(&touch).expect_err("nobody is there to take it");
    assert!(
        refused.to_string().contains("no document of the app"),
        "{refused}"
    );
    page.navigate(href.as_str().expect("a URL"))
        .expect("back to the app");
    wait_for("the app comes back", &|| {
        page.call("() => document.readyState === 'complete'")
            .is_ok_and(|is_new| is_new == true)
    });
    send_guarded(&mut lane, &tap).expect("the app takes a finger");
    assert_eq!(
        heard(&page),
        [
            "pointerdown touch 10 10 1 true",
            "pointerup touch 10 10 0 true"
        ]
    );
}

/// Every process, by its directory in `/proc`, its parent, its group and its command line.
#[cfg(target_os = "linux")]
fn processes() -> Vec<(std::path::PathBuf, u32, u32, String)> {
    std::fs::read_dir("/proc")
        .expect("the processes")
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let status = std::fs::read_to_string(entry.path().join("stat")).ok()?;
            // The name, in parentheses, may hold anything.
            let (_, fields) = status.rsplit_once(") ")?;
            let mut fields = fields.split(' ').skip(1).map(str::parse::<u32>);
            let (parent, group) = (fields.next()?.ok()?, fields.next()?.ok()?);
            let line = std::fs::read(entry.path().join("cmdline")).ok()?;
            let line = String::from_utf8_lossy(&line).replace('\0', " ");
            Some((entry.path(), parent, group, line))
        })
        .collect()
}

/// The process group and the profile of the browser this process started.
#[cfg(target_os = "linux")]
fn started_browser() -> (u32, String) {
    processes()
        .into_iter()
        .filter(|(_, parent, ..)| *parent == std::process::id())
        .find_map(|(_, _, group, line)| {
            let (_, rest) = line.split_once("--user-data-dir=")?;
            Some((group, rest.split(' ').next()?.to_owned()))
        })
        .expect("a browser runs")
}

/// Ends the page's renderer as a system out of memory does. `Page.crash` faults it instead, which a Linux host
/// may answer by writing its memory out first: on GitHub's, Chrome had told of no crash after a minute.
#[cfg(target_os = "linux")]
fn end_renderer(_: &ChromePage) {
    use rustix::process::{Pid, Signal, kill_process};

    let (group, _) = started_browser();
    let mut ended = 0;
    for (process, _, of, line) in processes() {
        if of != group || !line.contains("--type=renderer") {
            continue;
        }
        let id = process.file_name().and_then(|id| id.to_str());
        let id = id.and_then(|id| Pid::from_raw(id.parse().ok()?));
        // A spare renderer may end by itself.
        ended += u32::from(kill_process(id.expect("a process"), Signal::KILL).is_ok());
    }
    assert!(ended > 0, "the page has a renderer");
}

#[cfg(not(target_os = "linux"))]
fn end_renderer(page: &ChromePage) {
    page.crash();
}

/// Once Chrome tells of a crash, input fails at once with that reason, and nothing is left to release.
#[test]
fn a_page_that_crashes_is_told_of_at_once() {
    let Some((page, mut lane, _, _served)) = opened("crash") else {
        return;
    };
    let shift = OsEvent::KeyDown("Shift".into());
    lane.check(std::slice::from_ref(&shift))
        .expect("the lane takes it");
    lane.send(&shift).expect("Shift is down");
    end_renderer(&page);
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match page.call("() => 1") {
            Err(why) if why.to_string().contains("crashed") => break,
            still => assert!(
                std::time::Instant::now() < until,
                "it never crashed: {still:?}"
            ),
        }
    }
    let told = std::time::Instant::now();
    let refused = lane.send(&shift).expect_err("nobody is there to take it");
    assert!(refused.to_string().contains("crashed"), "{refused}");
    lane.release_all().expect("nothing is held");
    assert!(
        told.elapsed() < std::time::Duration::from_secs(5),
        "at once"
    );
}

/// No process of the browser listens on a port, and none is left, nor its profile, once the session ends.
#[cfg(target_os = "linux")]
#[test]
fn a_started_chrome_listens_on_nothing_and_leaves_nothing() {
    use std::path::PathBuf;

    let Some((page, lane, _, _served)) = opened("listeners") else {
        return;
    };
    let listening: Vec<String> = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .filter_map(|table| std::fs::read_to_string(table).ok())
        .flat_map(|table| {
            table
                .lines()
                .map(|line| line.split_whitespace().collect::<Vec<_>>())
                .filter(|row| row.get(3) == Some(&"0A"))
                .filter_map(|row| Some(format!("socket:[{}]", row.get(9)?)))
                .collect::<Vec<_>>()
        })
        .collect();
    assert!(!listening.is_empty(), "the page's server listens, at least");
    let (group, profile) = started_browser();
    let is_the_browsers = |of: u32, line: &str| of == group || line.contains(profile.as_str());
    let mut count = 0;
    for (process, _, of, line) in processes() {
        if !is_the_browsers(of, &line) {
            continue;
        }
        count += 1;
        let sockets = std::fs::read_dir(process.join("fd"))
            .into_iter()
            .flatten()
            .filter_map(|entry| std::fs::read_link(entry.ok()?.path()).ok());
        for socket in sockets {
            let socket = socket.to_string_lossy().into_owned();
            assert!(!listening.contains(&socket), "{line} listens");
        }
    }
    assert!(count > 2, "a browser is several processes: {count}");
    drop((page, lane));
    assert!(!PathBuf::from(&profile).exists(), "its profile is gone");
    // Its crash handler, in a group of its own, sees it go and follows.
    let limit = std::time::Duration::from_secs(5);
    eventually("every process of the browser goes", limit, || {
        let goes_on = processes()
            .into_iter()
            .any(|(_, _, of, line)| is_the_browsers(of, &line));
        (!goes_on).then_some(())
    });
}

/// The page `flui build web` writes, over a module that stands in for the
/// application's: it shows itself loading until the first frame, and what it
/// says when the application cannot start names the cause, unless a script of
/// the page takes that over.
#[test]
fn a_page_loads_until_its_first_frame_and_says_why_it_cannot_start() {
    const EMPTY: &[u8] = b"\0asm\x01\0\0\0";
    const LOADS: &str = "This page did not load.";
    const BROWSER: &str = "This browser cannot show this page.";
    const CRASH: &str = "This page stopped while it was starting.";
    let runs = |body: &str| Some(format!("export default async () => {{ {body} }};"));
    let draws = "dispatchEvent(new Event('flui-first-frame'));";
    let traps = "throw new WebAssembly.RuntimeError('trap');";
    // The module; the application it starts; what the page's own script does; whether the page shows
    // itself loading, and what it says.
    let cases = [
        (runs(""), Some(EMPTY), "", true, ""),
        (runs(draws), Some(EMPTY), "", false, ""),
        (None, Some(EMPTY), "", false, LOADS),
        (runs(""), None, "", false, LOADS),
        (runs(""), Some(b"no module".as_slice()), "", false, BROWSER),
        (runs(traps), Some(EMPTY), "", false, CRASH),
        (
            runs("throw 'what main answered';"),
            Some(EMPTY),
            "",
            false,
            CRASH,
        ),
        // An import the application calls fails as JavaScript does.
        (
            runs("localStorage.none.such;"),
            Some(EMPTY),
            "",
            false,
            CRASH,
        ),
        // The first frame is drawn after `main` has returned.
        (
            runs(&format!("requestAnimationFrame(() => {{ {traps} }});")),
            Some(EMPTY),
            "",
            false,
            CRASH,
        ),
        (
            runs(&format!("Promise.resolve().then(() => {{ {traps} }});")),
            Some(EMPTY),
            "",
            false,
            CRASH,
        ),
        // A stack that overflows is no `RuntimeError`.
        (
            runs("requestAnimationFrame(function deeper() { deeper(); });"),
            Some(EMPTY),
            "",
            false,
            CRASH,
        ),
        // Another script of the page fails on its own account.
        (
            runs(""),
            Some(EMPTY),
            "setTimeout(() => missing(), 50);",
            true,
            "",
        ),
        // The application went on past an error nobody caught.
        (
            runs(&format!(
                "requestAnimationFrame(() => {{ setTimeout(() => {{ {draws} }}, 50); missing(); }});"
            )),
            Some(EMPTY),
            "",
            false,
            "",
        ),
        // A frame after the first is the application's own affair.
        (
            runs(&format!(
                "{draws} requestAnimationFrame(() => {{ {traps} }});"
            )),
            Some(EMPTY),
            "",
            false,
            "",
        ),
        (
            None,
            Some(EMPTY),
            "addEventListener('flui-start-failed', (event) => event.preventDefault());",
            false,
            "",
        ),
    ];
    for (module, application, script, loading, says) in cases {
        let site = tempfile::tempdir().expect("a temporary directory");
        std::fs::create_dir(site.path().join("pkg")).expect("the bundle");
        let write = |name: &str, text: &str| {
            std::fs::write(site.path().join(name), text).expect("a file of the page");
        };
        write(
            "index.html",
            "<!doctype html><head><link rel=\"stylesheet\" href=\"pkg/flui.css\"></head><body>\
             <script src=\"own.js\"></script><script type=\"module\" src=\"pkg/flui.js\"></script></body>",
        );
        write("own.js", script);
        write(
            "pkg/flui.js",
            include_str!("../../flui-cli/templates/web/flui.js"),
        );
        write(
            "pkg/flui.css",
            include_str!("../../flui-cli/templates/web/flui.css"),
        );
        if let Some(application) = application {
            std::fs::write(site.path().join("pkg/app_bg.wasm"), application)
                .expect("the application");
        }
        if let Some(module) = &module {
            write("pkg/app.js", module);
        }
        let page = match ChromePage::open(site.path(), (400, 800)) {
            Ok(page) => page,
            Err(error) if error.is_cannot_verify() => {
                return not_run(Capability::Chrome, "page-start", error.to_string());
            }
            Err(error) => panic!("the page did not open: {error}"),
        };
        // The module settles in tasks after the page's load.
        let shown = page
            .call(
                "async () => {
                    await new Promise((done) => setTimeout(done, 200));
                    const failed = document.querySelector('.flui-failed[role=alert]');
                    return [
                        document.querySelector('.flui-loading[role=progressbar]') !== null,
                        failed?.querySelector('p').textContent ?? '',
                        failed === null || failed.querySelector('button') !== null,
                    ];
                }",
            )
            .expect("the page tells what it shows");
        assert_eq!(shown, json!([loading, says, true]), "{module:?} {script}");
    }
}
