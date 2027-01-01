//! Native recordings (ADR-0215 §4): checked-in journals of each backend's
//! plain readings, replayed through the shared decoder on any host, so
//! Linux CI exercises Win32, Apple, Android, X11, Wayland and browser translation.

#[cfg(all(debug_assertions, feature = "native-capture"))]
pub mod capture;
pub use flui_native::journal::codec;
// The family replays the conformance table's recording rows run on (`backend_conformance`).
pub(crate) mod families;

use std::fmt::Write as _;

use flui_platform::PlatformInput;
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{
    ButtonChange, PanZoomPhase, PenTool, PointerEvent, PointerKind, PointerRole, PointerSample,
    PointerSource, TouchpadSwipePhase,
};

use codec::{CodecError, NativeRecording};

/// A checked-in recording, read.
fn recording(text: &str) -> NativeRecording {
    NativeRecording::read(text.as_bytes()).expect("a checked-in recording reads")
}

/// `inputs` one event per line, in the terms a gesture consumer sees.
pub(crate) fn transcript(inputs: &[PlatformInput]) -> Vec<String> {
    inputs.iter().map(line).collect()
}

fn line(input: &PlatformInput) -> String {
    let Some(event) = input.as_pointer() else {
        return format!("{input:?}");
    };
    let mut out = String::new();
    match event {
        PointerEvent::Down(press) => {
            write_head(&mut out, "down", &press.pointer);
            write!(
                out,
                " b{} {:?}",
                press.button().number(),
                held(press.buttons())
            )
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, press.click_count, press.modifiers);
            write_sample(&mut out, &press.sample);
        }
        PointerEvent::Up(release) => {
            write_head(&mut out, "up", &release.pointer);
            write!(
                out,
                " b{} {:?}",
                release.button().number(),
                held(release.buttons())
            )
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, release.modifiers);
            write_sample(&mut out, &release.sample);
        }
        PointerEvent::ButtonChange(ButtonChange::Pressed(press)) => {
            write_head(&mut out, "press", &press.pointer);
            write!(
                out,
                " b{} {:?}",
                press.button().number(),
                held(press.buttons())
            )
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, press.click_count, press.modifiers);
            write_sample(&mut out, &press.sample);
        }
        PointerEvent::ButtonChange(ButtonChange::Released(release)) => {
            write_head(&mut out, "release", &release.pointer);
            write!(
                out,
                " b{} {:?}",
                release.button().number(),
                held(release.buttons())
            )
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, release.modifiers);
            write_sample(&mut out, &release.sample);
        }
        PointerEvent::Move(movement) => {
            write_head(&mut out, "move", &movement.pointer);
            write!(out, " {:?}", held(movement.buttons)).expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, movement.modifiers);
            write_sample(&mut out, movement.current());
            for (label, samples) in [
                ("coalesced", movement.coalesced()),
                ("predicted", movement.predicted()),
            ] {
                if samples.is_empty() {
                    continue;
                }
                write!(out, " {label}[").expect("BUG: a String accepts writes");
                for (index, sample) in samples.iter().enumerate() {
                    if index > 0 {
                        out.push(';');
                    }
                    write_sample(&mut out, sample);
                }
                out.push_str(" ]");
            }
        }
        PointerEvent::Cancel(cancel) => {
            write_head(&mut out, "cancel", &cancel.pointer);
            write!(out, " {:?} t={}", cancel.reason, cancel.time.as_nanos())
                .expect("BUG: a String accepts writes");
        }
        PointerEvent::Enter(signal) | PointerEvent::Leave(signal) => {
            let verb = if matches!(event, PointerEvent::Enter(_)) {
                "enter"
            } else {
                "leave"
            };
            write_head(&mut out, verb, &signal.pointer);
            write!(out, " t={}", signal.time.as_nanos()).expect("BUG: a String accepts writes");
            if let Some(position) = signal.position {
                let point = position.get();
                write!(out, " ({}, {})", point.x, point.y).expect("BUG: a String accepts writes");
            }
        }
        PointerEvent::Scroll(scroll) => {
            write_head(&mut out, "scroll", &scroll.pointer);
            write!(
                out,
                " {} {:?}({}, {})",
                scroll
                    .phase
                    .map_or("unphased".to_owned(), |phase| format!("{phase:?}")),
                scroll.delta.unit(),
                scroll.delta.x(),
                scroll.delta.y()
            )
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, scroll.modifiers);
            let point = scroll.position.get();
            write!(
                out,
                " t={} ({}, {})",
                scroll.time.as_nanos(),
                point.x,
                point.y
            )
            .expect("BUG: a String accepts writes");
        }
        PointerEvent::PanZoom(gesture) => {
            write_head(&mut out, "panzoom", gesture.pointer());
            match gesture.phase {
                PanZoomPhase::Start => out.push_str(" start"),
                PanZoomPhase::Update(transform) => write!(
                    out,
                    " update scale={:.3} rotation={:.3}",
                    transform.scale(),
                    transform.rotation()
                )
                .expect("BUG: a String accepts writes"),
                PanZoomPhase::End => out.push_str(" end"),
                PanZoomPhase::Cancelled => out.push_str(" cancelled"),
                _ => out.push_str(" ?"),
            }
            write_clicks(&mut out, None, gesture.modifiers);
            let point = gesture.position.get();
            write!(
                out,
                " t={} ({}, {})",
                gesture.time.as_nanos(),
                point.x,
                point.y
            )
            .expect("BUG: a String accepts writes");
        }
        PointerEvent::TouchpadHold(hold) => {
            write_head(&mut out, "hold", hold.pointer());
            write!(out, " {:?}", hold.phase).expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, hold.modifiers);
            let point = hold.position.get();
            write!(
                out,
                " t={} ({}, {})",
                hold.time.as_nanos(),
                point.x,
                point.y
            )
            .expect("BUG: a String accepts writes");
        }
        PointerEvent::TouchpadSwipe(swipe) => {
            write_head(&mut out, "swipe", swipe.pointer());
            match swipe.phase {
                TouchpadSwipePhase::Update(travel) => write!(
                    out,
                    " {} travel=({}, {})",
                    swipe.fingers,
                    travel.get().dx,
                    travel.get().dy
                ),
                phase => write!(out, " {} {phase:?}", swipe.fingers),
            }
            .expect("BUG: a String accepts writes");
            write_clicks(&mut out, None, swipe.modifiers);
            let point = swipe.position.get();
            write!(
                out,
                " t={} ({}, {})",
                swipe.time.as_nanos(),
                point.x,
                point.y
            )
            .expect("BUG: a String accepts writes");
        }
        PointerEvent::DeviceAdded(change) | PointerEvent::DeviceRemoved(change) => {
            let verb = if matches!(event, PointerEvent::DeviceAdded(_)) {
                "device+"
            } else {
                "device-"
            };
            write!(
                out,
                "{verb} d{} {} t={}",
                change.device.get(),
                kind(change.kind),
                change.time.as_nanos()
            )
            .expect("BUG: a String accepts writes");
        }
        other => write!(out, "{other:?}").expect("BUG: a String accepts writes"),
    }
    out
}

fn held(buttons: flui_platform::input::pointer::PointerButtons) -> Vec<u8> {
    buttons.iter().map(|button| button.number().get()).collect()
}

fn kind(kind: PointerKind) -> &'static str {
    match kind {
        PointerKind::Mouse => "mouse",
        PointerKind::Touch => "touch",
        PointerKind::Pen {
            tool: PenTool::Eraser,
        } => "eraser",
        PointerKind::Pen { .. } => "pen",
        PointerKind::Trackpad => "trackpad",
        PointerKind::Virtual => "virtual",
        _ => "unknown",
    }
}

/// `verb p<id><*primary> <kind> [d<device>]`.
fn write_head(out: &mut String, verb: &str, pointer: &PointerSource) {
    let primary = if pointer.role == PointerRole::Primary {
        "*"
    } else {
        ""
    };
    write!(
        out,
        "{verb} p{}{primary} {}",
        pointer.id.get(),
        kind(pointer.kind)
    )
    .expect("BUG: a String accepts writes");
    if let Some(device) = pointer.device {
        write!(out, " d{}", device.get()).expect("BUG: a String accepts writes");
    }
}

fn write_clicks(out: &mut String, clicks: Option<std::num::NonZeroU8>, modifiers: Modifiers) {
    if let Some(count) = clicks {
        write!(out, " x{count}").expect("BUG: a String accepts writes");
    }
    if modifiers != Modifiers::NONE {
        write!(out, " {modifiers:?}").expect("BUG: a String accepts writes");
    }
}

/// ` t=<ns> (<x>, <y>)` and each sensor the sample carries.
fn write_sample(out: &mut String, sample: &PointerSample) {
    let point = sample.position.get();
    write!(
        out,
        " t={} ({}, {})",
        sample.time.as_nanos(),
        point.x,
        point.y
    )
    .expect("BUG: a String accepts writes");
    if let Some(pressure) = sample.pressure {
        write!(out, " pressure={:.3}", pressure.get()).expect("BUG: a String accepts writes");
    }
    if let Some(orientation) = sample.orientation {
        write!(
            out,
            " altitude={:.3} azimuth={:.3}",
            orientation.altitude().unwrap_or(f64::NAN),
            orientation.azimuth().unwrap_or(f64::NAN)
        )
        .expect("BUG: a String accepts writes");
    }
    if let Some(twist) = sample.twist {
        write!(out, " twist={:.3}", twist.radians()).expect("BUG: a String accepts writes");
    }
    if let Some(size) = sample.contact_size {
        let size = size.get();
        write!(out, " size={}x{}", size.width, size.height).expect("BUG: a String accepts writes");
    }
}

/// The browser sessions a driver runs in Chrome have
/// no file system to write to (the page reports its recordings to the
/// driver), so the driver writes them to `FLUI_NATIVE_RECORDING_FRESH` and
/// this row holds each against its golden on the host; without that
/// directory there is nothing fresh to hold.
#[cfg(all(debug_assertions, feature = "native-capture"))]
#[cfg_attr(test, test)]
fn browser_sessions_hold_against_their_goldens() {
    let Some(directory) = std::env::var_os("FLUI_NATIVE_RECORDING_FRESH") else {
        eprintln!("no fresh browser recordings: a browser driver writes them");
        return;
    };
    let name = "web_bidi_mouse_pen_touch";
    let path = std::path::Path::new(&directory).join(format!("{name}.jsonl"));
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    capture::hold_against_golden(name, &recording(&text));
}

/// `text` replays to `expected`, one event per line.
fn assert_replays(text: &str, expected: &[&str]) {
    let replayed = transcript(
        &recording(text)
            .replay()
            .expect("a registry's recording replays"),
    );
    assert_eq!(replayed, expected, "replayed transcript");
}

/// A Win32 pen burst whose coalesced history shares one `dwTime`, a touch
/// lost to a capture change, and legacy mouse clicks counted by the OS
/// double-click settings.
#[cfg_attr(test, test)]
fn win32_pointer_info_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("win32_pen_touch_mouse.jsonl"),
        &[
            "device+ d1 pen t=2100000000",
            "enter p2* pen d1 t=2100000000 (200, 134)",
            "down p2* pen d1 b1 [1] t=2110000000 (201, 135) pressure=0.500 altitude=1.047 azimuth=0.000 twist=1.571",
            "move p2* pen d1 [1] t=2135000000 (206, 140) pressure=0.750 altitude=1.047 azimuth=0.000 twist=1.571 coalesced[ t=2118333300 (202, 136) pressure=0.625 altitude=1.047 azimuth=0.000 twist=1.571; t=2126666600 (204, 138) pressure=0.688 altitude=1.047 azimuth=0.000 twist=1.571 ]",
            "up p2* pen d1 b1 [] t=2140000000 (206, 140) pressure=0.000",
            "move p2* pen d1 [] t=2145000000 (208, 140) pressure=0.000",
            "leave p2* pen d1 t=2150000000 (208, 140)",
            "device+ d2 touch t=2200000000",
            "down p3* touch d2 b1 [1] t=2200000000 (400, 300) pressure=0.250 size=20x30",
            "move p3* touch d2 [1] t=2210000000 (408, 300) pressure=0.250 size=20x30",
            "cancel p3* touch d2 CaptureLost t=2215000000",
            "down p1* mouse b1 [1] x1 t=2300000000 (100, 100)",
            "up p1* mouse b1 [] t=2350000000 (100, 100)",
            "down p1* mouse b1 [1] x2 {CONTROL} t=2400000000 (101, 101)",
            "up p1* mouse b1 [] t=2450000000 (101, 101)",
        ],
    );
    // Captured on a Windows 11 host from `InjectSyntheticPointerInput`
    // (`a_captured_native_pointer_session_replays_to_what_it_delivered`):
    // every reading is stamped from its performance count, 10 MHz from the
    // anchor, not from its `dwTime`.
    assert_replays(
        include_str!("win32_injected_touch_and_pen.jsonl"),
        &[
            "device+ d1 touch t=78000100",
            "enter p2* touch d1 t=87645800 (40, 40)",
            "down p2* touch d1 b1 [1] t=87645800 (40, 40) pressure=0.500 size=20x30",
            "move p2* touch d1 [1] t=387645800 (46, 40) pressure=0.750 size=20x30",
            "up p2* touch d1 b1 [] t=687645800 (46, 40) pressure=0.000 size=20x30",
            "leave p2* touch d1 t=687645800 (46, 40)",
            "device+ d2 pen t=984000100",
            "device- d1 touch t=984000100",
            "enter p3* pen d2 t=991498300 (40, 40)",
            "down p3* pen d2 b1 [1] t=991498300 (40, 40) pressure=0.500 altitude=1.047 azimuth=0.000 twist=0.000",
            "move p3* pen d2 [1] t=1292498300 (46, 40) pressure=0.750 altitude=1.047 azimuth=0.000 twist=0.000",
            "up p3* pen d2 b1 [] t=1593498300 (46, 40) pressure=0.000 altitude=1.047 azimuth=0.000 twist=0.000",
            "leave p3* pen d2 t=1593498300 (46, 40)",
        ],
    );
    // Captured on a Windows 11 host from `SendInput`
    // (`a_captured_native_mouse_session_replays_to_what_it_delivered`): the
    // cursor's moves (legacy `WM_MOUSEMOVE` from `SetCursorPos`), the
    // presses (`WM_POINTER`) and the wheels (`WM_MOUSEWHEEL`) are one mouse,
    // a double click counts two, and the half detent toward the user is a
    // half detent of content scrolling up. The window's close abandons its
    // idle touchpad viewport, which delivers nothing.
    assert_replays(
        include_str!("win32_sent_mouse_and_wheel.jsonl"),
        &[
            "move p1* mouse [] t=110000000 (40, 40)",
            "down p1* mouse b1 [1] x1 t=141000000 (40, 40)",
            "up p1* mouse b1 [] t=188000000 (40, 40)",
            "down p1* mouse b1 [1] x2 t=219000000 (40, 40)",
            "up p1* mouse b1 [] t=266000000 (40, 40)",
            "move p1* mouse [] t=328000000 (46, 40)",
            "down p1* mouse b1 [1] x1 t=344000000 (46, 40)",
            "press p1* mouse b2 [1, 2] x1 t=391000000 (46, 40)",
            "release p1* mouse b2 [1] t=438000000 (46, 40)",
            "up p1* mouse b1 [] t=485000000 (46, 40)",
            "down p1* mouse b1 [1] x1 {CONTROL} t=563000000 (46, 40)",
            "up p1* mouse b1 [] {CONTROL} t=610000000 (46, 40)",
            "scroll p1* mouse unphased Detents(0, -1) t=688000000 (46, 40)",
            "scroll p1* mouse unphased Detents(1, 0) t=735000000 (46, 40)",
            "scroll p1* mouse unphased Detents(0, 0.5) t=766000000 (46, 40)",
        ],
    );
}

/// A Win32 precision touchpad at 150% scale with the cursor at device pixel
/// (300, 240) (logical (200, 160)): a pan that flings into momentum, a
/// pinch, and a pan the window abandons mid-manipulation, each stamped from
/// the performance counter. Hand-written from the documented callback order,
/// not captured.
#[cfg_attr(test, test)]
fn win32_direct_manipulation_recording_decodes_to_scroll_and_pinch() {
    assert_replays(
        include_str!("win32_direct_manipulation.jsonl"),
        // Each manipulation's fingers rest until its pan or pinch passes the
        // slop: a hold begins at `Running` and is cancelled as the gesture
        // begins. Each hold and the pinch are trackpad contacts of their own.
        &[
            "hold p1* trackpad Begin t=1001000000 (200, 160)",
            "hold p1* trackpad Cancelled t=1004000000 (200, 160)",
            "scroll p1* mouse Began Pixels(0, 4) t=1004000000 (200, 160)",
            "scroll p1* mouse Changed Pixels(0, 4) t=1006000000 (200, 160)",
            "scroll p1* mouse Changed Pixels(-2, 6) t=1008000000 (200, 160)",
            "scroll p1* mouse Ended Pixels(0, 0) t=1010000000 (200, 160)",
            "scroll p1* mouse MomentumBegan Pixels(0, 0) t=1010000000 (200, 160)",
            "scroll p1* mouse MomentumChanged Pixels(-1, 5) t=1012000000 (200, 160)",
            "scroll p1* mouse MomentumChanged Pixels(0, 3) t=1014000000 (200, 160)",
            "scroll p1* mouse MomentumEnded Pixels(0, 0) t=1016000000 (200, 160)",
            "hold p2* trackpad Begin t=1040000000 (200, 160)",
            "hold p2* trackpad Cancelled t=1042000000 (200, 160)",
            "panzoom p3* trackpad start t=1042000000 (200, 160)",
            "panzoom p3* trackpad update scale=1.100 rotation=0.000 t=1042000000 (200, 160)",
            "panzoom p3* trackpad update scale=1.250 rotation=0.000 t=1044000000 (200, 160)",
            "panzoom p3* trackpad end t=1046000000 (200, 160)",
            "hold p4* trackpad Begin t=1060000000 (200, 160)",
            "hold p4* trackpad Cancelled t=1062000000 (200, 160)",
            "scroll p1* mouse Began Pixels(0, 6) t=1062000000 (200, 160)",
            "scroll p1* mouse Cancelled Pixels(0, 0) t=1063000000 (200, 160)",
        ],
    );
}

/// AppKit mouse clicks counted by the platform, a force-touch pressure move
/// and a pinch-and-rotate gesture session, stamped on system uptime.
#[cfg_attr(test, test)]
fn appkit_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("appkit_mouse_and_pinch.jsonl"),
        &[
            "enter p1* mouse t=3062500000 (50, 60)",
            "move p1* mouse [] t=3125000000 (52, 61)",
            "down p1* mouse b1 [1] x1 t=3250000000 (52, 61)",
            "up p1* mouse b1 [] t=3312500000 (52, 61)",
            "down p1* mouse b1 [1] x2 {SHIFT} t=3375000000 (52, 61)",
            "up p1* mouse b1 [] {SHIFT} t=3437500000 (52, 61)",
            "move p1* mouse [] t=3500000000 (53, 61) pressure=0.500",
            "panzoom p2* trackpad start t=3562500000 (100, 80)",
            "panzoom p2* trackpad update scale=1.250 rotation=0.000 t=3625000000 (100, 80)",
            "panzoom p2* trackpad update scale=1.250 rotation=0.500 t=3687500000 (102, 80)",
            "panzoom p2* trackpad update scale=1.500 rotation=0.500 t=3750000000 (102, 80)",
            "panzoom p2* trackpad end t=3937500000 (102, 80)",
            "leave p1* mouse t=4000000000 (53, 61)",
        ],
    );
}

/// UIKit touches stamped on system uptime, a second finger that is not
/// primary, a system cancel, and a Pencil whose hover is stamped on the
/// event epoch and whose contact keeps the reserved identity.
#[cfg_attr(test, test)]
fn uikit_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("uikit_touches_and_pencil.jsonl"),
        &[
            "down p2* touch b1 [1] t=4125000000 (100, 200) pressure=0.250 size=20x20",
            "down p3 touch b1 [1] t=4187500000 (150, 200) pressure=0.500 size=18x18",
            "move p2* touch [1] t=4250000000 (104, 200) pressure=0.250 size=20x20",
            "up p3 touch b1 [] t=4312500000 (150, 200) pressure=0.000 size=18x18",
            "cancel p2* touch Platform t=4375000000",
            "enter p1* pen t=4600000000 (300, 300)",
            "move p1* pen [] t=4600000000 (300, 300) altitude=1.000 azimuth=0.500",
            "down p1* pen b1 [1] t=4625000000 (301, 300) pressure=0.500 altitude=0.750 azimuth=0.500",
            "move p1* pen [1] t=4687500000 (303, 302) pressure=0.625 altitude=0.750 azimuth=0.500",
            "up p1* pen b1 [] t=4750000000 (303, 302) pressure=0.000 altitude=0.750 azimuth=0.500",
            "move p1* pen [] t=4800000000 (303, 302) altitude=0.750 azimuth=0.500",
            "leave p1* pen t=4850000000 (303, 302)",
        ],
    );
}

/// Android multi-touch with a historical batch, and a stylus whose device is
/// removed mid-contact.
#[cfg_attr(test, test)]
fn android_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("android_touches_and_stylus.jsonl"),
        &[
            "device+ d1 unknown t=1000000000",
            "down p1* touch d1 b1 [1] t=1000000000 (100, 200) pressure=0.500 size=20x20",
            "down p2 touch d1 b1 [1] t=1010000000 (300, 200) pressure=0.500 size=20x20",
            "move p1* touch d1 [1] t=1016000000 (104, 200) pressure=0.500 size=20x20 coalesced[ t=1012000000 (102, 200) pressure=0.500 size=20x20 ]",
            "up p2 touch d1 b1 [] t=1020000000 (300, 200) pressure=0.500 size=20x20",
            "device+ d2 unknown t=1030000000",
            "down p3* pen d2 b1 [1] t=1030000000 (50, 50) pressure=0.750 altitude=1.250 azimuth=0.500",
            "cancel p3* pen d2 DeviceRemoved t=1040000000",
            "device- d2 pen t=1040000000",
            "up p1* touch d1 b1 [] t=1050000000 (104, 200) pressure=0.500 size=20x20",
        ],
    );
}

/// `text`'s replay as verb, pointer and kind, a run of one such line counted
/// once: the order of who entered, pressed, moved, pinched or scrolled.
fn outline(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for line in transcript(
        &recording(text)
            .replay()
            .expect("a registry's recording replays"),
    ) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        let head = tokens.iter().take(3).copied().collect::<Vec<_>>().join(" ");
        // A scroll's or pan-zoom's phase follows its device, when it has one.
        let phase = tokens
            .iter()
            .skip(3)
            .find(|token| !(token.starts_with('d') && token[1..].parse::<u64>().is_ok()));
        let head = match phase {
            Some(phase) if line.starts_with("scroll") || line.starts_with("panzoom") => {
                format!("{head} {phase}")
            }
            _ => head,
        };
        if lines.last() != Some(&head) {
            lines.push(head);
        }
    }
    lines
}

/// Captured on a Samsung Galaxy S21 (Android 15) on a device run:
/// `adb shell input` touches, a stylus
/// and a mouse from the system's one virtual device; a `uinput` pen that
/// keeps one identity from hover through contact and back; a `uinput`
/// touchpad whose pinch is `PanZoom` about its cursor and whose two-finger
/// scroll is phased `Scroll` from it, its fake fingers never touches.
#[cfg_attr(test, test)]
fn android_device_recordings_decode_to_their_host_input() {
    assert_eq!(
        outline(include_str!("android_input_touch_stylus_mouse.jsonl")),
        [
            "device+ d1 unknown",
            "down p1* touch",
            "up p1* touch",
            "down p2* touch",
            "move p2* touch",
            "up p2* touch",
            // `input stylus` sends no hover: the pen stays in range between
            // its taps, one identity, until the dispatcher's exit.
            "down p3* pen",
            "up p3* pen",
            "down p3* pen",
            "move p3* pen",
            "up p3* pen",
            "leave p3* pen",
            "down p4* mouse",
            "up p4* mouse",
        ]
    );
    assert_eq!(
        outline(include_str!("android_uinput_stylus_hover_and_tilt.jsonl")),
        [
            "device+ d1 unknown",
            "enter p1* pen",
            "move p1* pen",
            "down p1* pen",
            "move p1* pen",
            "up p1* pen",
            "move p1* pen",
            "leave p1* pen",
        ]
    );
    assert_eq!(
        outline(include_str!(
            "android_uinput_touchpad_pinch_and_scroll.jsonl"
        )),
        [
            "device+ d1 unknown",
            "enter p1* mouse",
            "move p1* mouse",
            "panzoom p2* trackpad start",
            "panzoom p2* trackpad update",
            "panzoom p2* trackpad end",
            "move p1* mouse",
            "scroll p1* mouse Began",
            "scroll p1* mouse Changed",
            "scroll p1* mouse Ended",
            "move p1* mouse",
            "leave p1* mouse",
        ]
    );
}

/// A Weston seat (`wayland_input`, Weston's X11 backend driven through
/// XTest): the cursor's enter and move, a click, and a wheel notch as one
/// notched step in detents. Weston stamps this backend's events on the X
/// server's clock, not the monotonic one, so every reading carries its
/// arrival.
#[cfg_attr(test, test)]
fn wayland_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("wayland_weston_mouse_wheel.jsonl"),
        &[
            "device+ d1 mouse t=466170",
            "enter p1* mouse d1 t=36354921 (512, 384)",
            "move p1* mouse d1 [] t=46830826 (100, 120)",
            "down p1* mouse d1 b1 [1] t=67347279 (100, 120)",
            "up p1* mouse d1 b1 [] t=67349665 (100, 120)",
            "scroll p1* mouse d1 unphased Detents(0, -1) t=67351510 (100, 120)",
        ],
    );
    // The compositor the test scripts (`wayland_scripted`): two touch
    // points with a frame per report, a third the compositor takes back, and
    // a touchpad pinch about the cursor, its scale and its turn each a
    // reading of the gesture's own contact and one update for each report.
    assert_replays(
        include_str!("wayland_scripted_touch_and_pinch.jsonl"),
        &[
            "device+ d1 mouse t=950912",
            "device+ d2 touch t=950912",
            "down p2* touch d2 b1 [1] t=19149017 (100, 80)",
            "down p3 touch d2 b1 [1] t=19151082 (200, 80)",
            "move p3 touch d2 [1] t=19151942 (210, 90)",
            "up p2* touch d2 b1 [] t=19152750 (100, 80)",
            "up p3 touch d2 b1 [] t=19153219 (210, 90)",
            "down p4* touch d2 b1 [1] t=19154290 (50, 50)",
            "cancel p4* touch d2 Platform t=19154771",
            "enter p1* mouse d1 t=19300197 (40, 30)",
            "device+ d3 trackpad t=19305074",
            "panzoom p5* trackpad d3 start t=19305074 (40, 30)",
            "panzoom p5* trackpad d3 update scale=1.500 rotation=0.175 t=19305769 (44, 28)",
            "panzoom p5* trackpad d3 update scale=2.000 rotation=0.175 t=19306491 (44, 28)",
            "panzoom p5* trackpad d3 end t=19306991 (44, 28)",
        ],
    );
    // The scripted compositor's pen (`zwp_tablet_tool_v2`, pressure and
    // tilt): in, a tilted hover, a press, a harder drag, a lift whose frame
    // drops the pressure to 0, and out.
    assert_replays(
        include_str!("wayland_scripted_pen.jsonl"),
        &[
            "device+ d1 mouse t=1007050",
            "device+ d2 pen t=1026302",
            "enter p2* pen d2 t=23160723 (60, 40)",
            "move p2* pen d2 [] t=23160723 (60, 40)",
            "move p2* pen d2 [] t=23162488 (64, 44) pressure=0.000 altitude=1.004 azimuth=5.849",
            "down p2* pen d2 b1 [1] t=23163922 (64, 44) pressure=0.250 altitude=1.004 azimuth=5.849",
            "move p2* pen d2 [1] t=23164940 (80, 50) pressure=0.750 altitude=1.004 azimuth=5.849",
            "move p2* pen d2 [1] t=23165804 (80, 50) pressure=0.000 altitude=1.004 azimuth=5.849",
            "up p2* pen d2 b1 [] t=23165804 (80, 50) pressure=0.000 altitude=1.004 azimuth=5.849",
            "leave p2* pen d2 t=23166655 (80, 50)",
        ],
    );
}
/// XInput 2 on a real X server, driven by XTest (`x11_input` in the
/// `x11_window` harness): the master pointer's cursor entering, a drag, the
/// right button, a whole detent of the legacy wheel each way, a
/// Control-held click and a leave.
#[cfg_attr(test, test)]
fn x11_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("x11_xtest_mouse_and_wheel.jsonl"),
        &[
            "device+ d1 mouse t=51656",
            "enter p1* mouse d1 t=637970365 (50, 40)",
            "move p1* mouse d1 [] t=637970365 (50, 40)",
            "down p1* mouse d1 b1 [1] t=677970365 (50, 40)",
            "move p1* mouse d1 [1] t=718970365 (60, 40)",
            "up p1* mouse d1 b1 [] t=758970365 (60, 40)",
            "down p1* mouse d1 b2 [2] t=798970365 (60, 40)",
            "up p1* mouse d1 b2 [] t=838970365 (60, 40)",
            "scroll p1* mouse d1 unphased Detents(0, 1) t=879970365 (60, 40)",
            "scroll p1* mouse d1 unphased Detents(0, -1) t=959970365 (60, 40)",
            "down p1* mouse d1 b1 [1] {CONTROL} t=1080970365 (60, 40)",
            "up p1* mouse d1 b1 [] {CONTROL} t=1121970365 (60, 40)",
            "leave p1* mouse d1 t=1201970365 (830, 641)",
        ],
    );
}

/// DOM pointer events: a pen move carrying the browser's coalesced and
/// predicted events, a mouse chord, and a touch the browser cancelled.
#[cfg_attr(test, test)]
fn web_recordings_decode_to_their_host_input() {
    assert_replays(
        include_str!("web_pen_mouse_touch.jsonl"),
        &[
            "enter p1* pen t=5000000000 (10, 10)",
            "down p1* pen b1 [1] t=5010000000 (10, 10) pressure=0.500 altitude=1.250 azimuth=0.500 twist=0.785",
            "move p1* pen [1] t=5018000000 (14, 10) pressure=0.500 coalesced[ t=5014000000 (12, 10) pressure=0.500 ] predicted[ t=5022000000 (16, 10) pressure=0.500 ]",
            "up p1* pen b1 [] t=5030000000 (14, 10) pressure=0.000",
            "leave p1* pen t=5040000000 (14, 10)",
            "down p2* mouse b1 [1] t=5100000000 (50, 50)",
            "press p2* mouse b2 [1, 2] t=5110000000 (50, 50)",
            "release p2* mouse b1 [2] t=5120000000 (51, 50)",
            "up p2* mouse b2 [] t=5130000000 (51, 50)",
            "down p3* touch b1 [1] t=5200000000 (70, 70)",
            "cancel p3* touch Platform t=5210000000",
        ],
    );
}

/// Trusted input Chrome delivered to the web backend over WebDriver BiDi
/// (over a browser driver): a click, a double click, a drag and a
/// secondary click of the mouse, a pen stroke with pressure, angles and
/// twist, and two touches moving and lifting one at a time.
#[cfg_attr(test, test)]
fn web_bidi_recording_decodes_to_its_host_input() {
    assert_replays(
        include_str!("web_bidi_mouse_pen_touch.jsonl"),
        &[
            "enter p1* mouse t=71099999 (100, 100)",
            "move p1* mouse [] t=71099999 (100, 100)",
            "down p1* mouse b1 [1] t=217099999 (100, 100)",
            "up p1* mouse b1 [] t=218799999 (100, 100)",
            "down p1* mouse b1 [1] t=834000000 (100, 100)",
            "up p1* mouse b1 [] t=834699999 (100, 100)",
            "down p1* mouse b1 [1] t=835199999 (100, 100)",
            "up p1* mouse b1 [] t=835599999 (100, 100)",
            "move p1* mouse [] t=1445599999 (120, 120)",
            "down p1* mouse b1 [1] t=1507099999 (120, 120)",
            "move p1* mouse [1] t=1507699999 (140, 125)",
            "move p1* mouse [1] t=1569500000 (160, 130)",
            "up p1* mouse b1 [] t=1615699999 (160, 130)",
            "down p1* mouse b2 [2] t=1616199999 (160, 130)",
            "up p1* mouse b2 [] t=1616699999 (160, 130)",
            "move p1* mouse [] t=1617099999 (130, 90)",
            "enter p2* pen t=1769599999 (200, 150)",
            "down p2* pen b1 [1] t=1769599999 (200, 150) pressure=0.500 altitude=1.048 azimuth=0.484 twist=1.571 size=1x1",
            "move p2* pen [1] t=1816000000 (210, 155) pressure=0.750 altitude=1.048 azimuth=0.484 twist=1.571 size=1x1",
            "up p2* pen b1 [] t=1877500000 (210, 155) pressure=0.000 altitude=1.571 azimuth=0.000 twist=0.000 size=1x1",
            "down p3* touch b1 [1] t=1881799999 (300, 200) pressure=0.250 size=20x30",
            "down p4 touch b1 [1] t=1881899999 (330, 220) pressure=0.250 size=20x30",
            "move p3* touch [1] t=1940599999 (310, 200) pressure=0.250 size=20x30",
            "move p4 touch [1] t=2003899999 (320, 230) pressure=0.250 size=20x30",
            "up p3* touch b1 [] t=2066399999 (310, 200) pressure=0.000 size=1x1",
            "up p4 touch b1 [] t=2129599999 (320, 230) pressure=0.000 size=1x1",
        ],
    );
}

/// Every checked-in recording, by name.
const RECORDINGS: [(&str, &str); 16] = [
    (
        "wayland_scripted_pen",
        include_str!("wayland_scripted_pen.jsonl"),
    ),
    (
        "wayland_scripted_touch_and_pinch",
        include_str!("wayland_scripted_touch_and_pinch.jsonl"),
    ),
    (
        "wayland_weston_mouse_wheel",
        include_str!("wayland_weston_mouse_wheel.jsonl"),
    ),
    (
        "android_input_touch_stylus_mouse",
        include_str!("android_input_touch_stylus_mouse.jsonl"),
    ),
    (
        "android_uinput_stylus_hover_and_tilt",
        include_str!("android_uinput_stylus_hover_and_tilt.jsonl"),
    ),
    (
        "android_uinput_touchpad_pinch_and_scroll",
        include_str!("android_uinput_touchpad_pinch_and_scroll.jsonl"),
    ),
    (
        "win32_sent_mouse_and_wheel",
        include_str!("win32_sent_mouse_and_wheel.jsonl"),
    ),
    (
        "win32_direct_manipulation",
        include_str!("win32_direct_manipulation.jsonl"),
    ),
    (
        "win32_pen_touch_mouse",
        include_str!("win32_pen_touch_mouse.jsonl"),
    ),
    (
        "win32_injected_touch_and_pen",
        include_str!("win32_injected_touch_and_pen.jsonl"),
    ),
    (
        "appkit_mouse_and_pinch",
        include_str!("appkit_mouse_and_pinch.jsonl"),
    ),
    (
        "uikit_touches_and_pencil",
        include_str!("uikit_touches_and_pencil.jsonl"),
    ),
    (
        "android_touches_and_stylus",
        include_str!("android_touches_and_stylus.jsonl"),
    ),
    (
        "web_pen_mouse_touch",
        include_str!("web_pen_mouse_touch.jsonl"),
    ),
    (
        "web_bidi_mouse_pen_touch",
        include_str!("web_bidi_mouse_pen_touch.jsonl"),
    ),
    (
        "x11_xtest_mouse_and_wheel",
        include_str!("x11_xtest_mouse_and_wheel.jsonl"),
    ),
];

/// The codec writes each checked-in recording back byte for byte: the files
/// are in the written form, every field read is written, and the header's
/// device list is the one the rows imply.
#[cfg_attr(test, test)]
fn native_recordings_write_back_byte_for_byte() {
    for (name, text) in RECORDINGS.into_iter().chain(families::FAMILY_RECORDINGS) {
        let mut written = Vec::new();
        recording(text)
            .write(&mut written)
            .expect("a read recording writes");
        assert_eq!(
            String::from_utf8(written).expect("JSON is UTF-8"),
            text.replace("\r\n", "\n"),
            "{name}"
        );
    }
}

/// Each checked-in recording reads into `flui-protocol`'s schema alone and
/// writes back byte for byte, as a reader without this crate (the driver)
/// reads it: the schema, not the core codec, is the format.
#[cfg_attr(test, test)]
fn native_recordings_read_through_the_protocol_schema() {
    use flui_protocol::native_recording::{FORMAT_VERSION, Header, Row};
    for (name, text) in RECORDINGS.into_iter().chain(families::FAMILY_RECORDINGS) {
        let text = text.replace("\r\n", "\n");
        let mut lines = text.lines();
        let header: Header = serde_json::from_str(lines.next().expect("a header line"))
            .unwrap_or_else(|error| panic!("{name}: the header reads: {error}"));
        assert_eq!(header.flui_native_recording, FORMAT_VERSION, "{name}");
        let mut written = vec![serde_json::to_string(&header).expect("a header writes")];
        for (index, line) in lines.enumerate() {
            let row: Row = serde_json::from_str(line)
                .unwrap_or_else(|error| panic!("{name}: row {} reads: {error}", index + 2));
            written.push(serde_json::to_string(&row).expect("a row writes"));
        }
        assert_eq!(written.join("\n") + "\n", text, "{name}");
    }
}

fn read_error(text: &str) -> CodecError {
    NativeRecording::read(text.as_bytes()).expect_err("the recording is refused")
}

const HEADER: &str = r#"{"flui_native_recording":4,"backend":"web","epoch_ns":0,"uptime_ns":0,"devices":[{"device":4,"kinds":["touch"]}]}"#;

/// An unknown row, action or kind is a typed error naming its line and
/// spelling, never a skipped row; an unknown field is skipped.
#[cfg_attr(test, test)]
fn an_unknown_native_variant_is_a_typed_error_not_a_skipped_row() {
    let touch = r#""contact":1,"kind":"touch","action":"move","time":{"epoch_ns":5}"#;
    for (case, row, tag) in [
        ("row", r#"{"row":"teleport"}"#, "teleport"),
        (
            "action",
            r#"{"row":"reading","reading":{"contact":1,"kind":"touch","action":"hover","time":{"epoch_ns":5}}}"#,
            "hover",
        ),
        (
            "kind",
            r#"{"row":"reading","reading":{"contact":1,"kind":"glove","action":"move","time":{"epoch_ns":5}}}"#,
            "glove",
        ),
        (
            "clock",
            r#"{"row":"reading","reading":{"contact":1,"kind":"touch","action":"move","time":{"sundial":5}}}"#,
            "sundial",
        ),
    ] {
        let text = format!("{HEADER}\n{{\"row\":\"reading\",\"reading\":{{{touch}}}}}\n{row}\n");
        assert!(
            matches!(
                read_error(&text),
                CodecError::UnknownVariant { line: 3, tag: found } if found == tag
            ),
            "{case}"
        );
    }
    let skipped = format!(
        "{HEADER}\n{{\"row\":\"reading\",\"later\":1,\"reading\":{{{touch},\"altitude_hint\":2}}}}\n"
    );
    assert_eq!(
        NativeRecording::read(skipped.as_bytes())
            .expect("unknown fields are skipped")
            .rows
            .len(),
        1
    );
}

/// Another major version, a value outside its range and a device the header
/// does not declare are refused.
#[cfg_attr(test, test)]
fn a_native_recording_outside_its_format_is_refused() {
    for version in [2, 5] {
        let header = HEADER.replace(
            r#""flui_native_recording":4"#,
            &format!(r#""flui_native_recording":{version}"#),
        );
        assert!(matches!(
            read_error(&header),
            CodecError::Version { found, oldest: 3, supported: 4 } if found == version
        ));
    }
    let zero_frequency = HEADER.replace(
        r#""uptime_ns":0"#,
        r#""uptime_ns":0,"counter":{"count":1,"frequency":0}"#,
    );
    assert!(matches!(
        read_error(&zero_frequency),
        CodecError::Invalid { line: 1, .. }
    ));
    for (case, device, kind) in [
        ("unknown device", 5, "touch"),
        ("undeclared kind", 4, "pen"),
    ] {
        let text = format!(
            "{HEADER}\n{{\"row\":\"reading\",\"reading\":{{\"device\":{device},\"contact\":1,\"kind\":\"{kind}\",\"action\":\"enter\",\"time\":{{\"epoch_ns\":5}}}}}}\n"
        );
        assert!(
            matches!(
                read_error(&text),
                CodecError::UndeclaredDevice { line: 2, device: found } if found == device
            ),
            "{case}"
        );
    }
    let button = format!(
        "{HEADER}\n{{\"row\":\"reading\",\"reading\":{{\"contact\":1,\"kind\":\"touch\",\"action\":{{\"press\":0}},\"time\":{{\"epoch_ns\":5}}}}}}\n"
    );
    assert!(matches!(
        read_error(&button),
        CodecError::Invalid { line: 2, .. }
    ));
}

/// A device pixel ratio no screen has (zero, negative, or outside
/// `DevicePixelRatio::MIN..=MAX`) is refused as the typed `Ratio` error on
/// the line that holds it, wherever a row holds one: a reading's scale, a
/// wheel's, a touchpad viewport's, a display's scale factor, a window's
/// metrics and the pixel ratio of the system's mouse and touch geometry.
/// JSON has no spelling for a non-finite number, so the parser refuses those
/// first. A version 3 recording, whose fields are version 4's, reads row by
/// row: a ratio in range is taken, one outside it refused the same way.
#[cfg_attr(test, test)]
fn a_ratio_no_screen_has_is_refused_where_a_recording_holds_it() {
    /// A row of one kind holding a ratio.
    type RowAt = fn(f64) -> String;
    /// A window's snapshot at scale one, whose scale each case replaces.
    const WINDOW_STATE: &str = r#"{"row":"state","state":{"revision":0,"outer":{"position":{"display":1,"at":[0.0,0.0]},"size":[800.0,600.0]},"content_size":[800.0,600.0],"mode":"normal","visible":true,"occluded":false,"focused":true,"title":"FLUI Window","constraints":{},"resizable":true,"frame":"system","display":1,"metrics":{"physical":[800,600],"scale":1.0},"appearance":"light","safe_area":[0.0,0.0,0.0,0.0],"execution":"running","hovered":false,"active":true,"capabilities":{"sets_title":"native","sets_position":"native","sets_size":"native","sets_constraints":"native","sets_resizable":"native","sets_frame":"native","app_title_bar":"native","minimizes":"native","maximizes":"native","enters_fullscreen":"native","hides":"native","shows":"native","activates":"native","closes":"native","material":"native","reports_presentation":"native","observes_position":"native","observes_minimized":"native","places_at_open":"native","frame_rate_hint":"native"}}}"#;

    let reading = |scale: f64| {
        format!(
            r#"{{"row":"reading","reading":{{"contact":1,"kind":"touch","action":"move","time":{{"epoch_ns":5}},"position":[1.0,2.0],"scale":{scale:?}}}}}"#
        )
    };
    let wheel = |scale: f64| {
        format!(
            r#"{{"row":"wheel","wheel":{{"axis":"vertical","distance":120,"position":[1.0,2.0],"scale":{scale:?},"time_ns":5}}}}"#
        )
    };
    let viewport = |scale: f64| {
        format!(
            r#"{{"row":"viewport","viewport":{{"status":"running"}},"time":{{"epoch_ns":5}},"position":[1.0,2.0],"scale":{scale:?}}}"#
        )
    };
    let display = |scale: f64| {
        format!(
            r#"{{"row":"displays","read":{{"observed":{{"revision":1,"displays":[{{"label":1,"name":"Panel","origin":[0,0],"extent":[100.0,100.0],"usable":[0.0,0.0,100.0,100.0],"scale_factor":{scale:?},"color":{{"absent":"not_yet_on_this_host"}}}}]}}}}}}"#
        )
    };
    let mouse_geometry = |ratio: f64| {
        format!(
            r#"{{"row":"preferences","read":{{"observed":{{"gestures":{{"native_mouse_geometry":{{"double_click_area":[4,4],"drag_tolerance":[2,3],"pixel_ratio":{ratio:?}}}}}}}}}}}"#
        )
    };
    let touch_geometry = |ratio: f64| {
        format!(
            r#"{{"row":"preferences","read":{{"observed":{{"gestures":{{"native_touch_geometry":{{"touch_slop":8,"double_tap_slop":100,"min_fling":50,"max_fling":8000,"pixel_ratio":{ratio:?}}}}}}}}}}}"#
        )
    };
    let window_state =
        |scale: f64| WINDOW_STATE.replace(r#""scale":1.0"#, &format!(r#""scale":{scale:?}"#));
    let registry = HEADER;
    let platform =
        r#"{"flui_native_recording":4,"backend":"headless","stream":"platform","devices":[]}"#;
    let window =
        r#"{"flui_native_recording":4,"backend":"headless","stream":"window_state","devices":[]}"#;
    let rows: [(&str, &str, RowAt); 7] = [
        ("reading", registry, reading),
        ("wheel", registry, wheel),
        ("viewport", registry, viewport),
        ("display", platform, display),
        ("mouse geometry", platform, mouse_geometry),
        ("touch geometry", platform, touch_geometry),
        ("window state", window, window_state),
    ];
    for (case, current, row) in rows {
        let previous = current.replace(
            r#""flui_native_recording":4"#,
            r#""flui_native_recording":3"#,
        );
        for header in [current, previous.as_str()] {
            let text = format!("{header}\n{}\n", row(2.0));
            NativeRecording::read(text.as_bytes()).unwrap_or_else(|error| {
                panic!("{case} under {header}: a ratio a screen has reads: {error}")
            });
            for refused in [0.0, -2.0, 1.0 / 64.0, 64.0] {
                let text = format!("{header}\n{}\n", row(refused));
                assert!(
                    matches!(
                        read_error(&text),
                        CodecError::Ratio { line: 2, ratio } if ratio == refused
                    ),
                    "{case} at {refused} under {header}: refused as a ratio no screen has"
                );
            }
        }
    }
}

/// A recording is untrusted input: a line past the line bound is refused
/// before it is parsed, a row past the row bound is refused, and a store
/// lock past its bounds, with an edit under a read lock, an inverted range
/// or an answer and an error at once is refused naming its line, before any
/// of its calls is built.
#[cfg_attr(test, test)]
fn a_native_recording_past_its_bounds_is_refused() {
    use flui_protocol::native_recording::{
        MAX_LINE_BYTES, MAX_RECORDING_BYTES, MAX_ROWS, MAX_STORE_STEPS, MAX_STORE_TEXT_BYTES,
    };

    let window =
        r#"{"flui_native_recording":4,"backend":"headless","stream":"window","devices":[]}"#;
    // A line past the bound is too long whatever it holds: a multi-byte character the bound
    // cuts in two (both alignments of `é` against it) is no malformed line.
    for (case, pad) in [
        ("ASCII", "x".repeat(MAX_LINE_BYTES)),
        ("two-byte characters", "é".repeat(MAX_LINE_BYTES / 2 + 1)),
        (
            "two-byte characters, shifted by one",
            format!("x{}", "é".repeat(MAX_LINE_BYTES / 2 + 1)),
        ),
    ] {
        let long = format!("{window}\n{{\"row\":\"reopen\",\"pad\":\"{pad}\"}}\n");
        assert!(
            matches!(
                read_error(&long),
                CodecError::LineTooLong { line: 2, limit } if limit == MAX_LINE_BYTES
            ),
            "{case}"
        );
    }
    let many = format!("{window}\n{}", "\n".repeat(MAX_ROWS + 1));
    assert!(matches!(
        read_error(&many),
        CodecError::TooManyRows { line, limit } if limit == MAX_ROWS && line == MAX_ROWS as u64 + 2
    ));
    // A recording exactly at the byte bound reads; one byte past it is
    // refused at the line that passes it.
    let mut whole = format!("{window}\n");
    while whole.len() < MAX_RECORDING_BYTES {
        let room = (MAX_RECORDING_BYTES - whole.len()).min(MAX_LINE_BYTES + 1);
        whole.push_str(&" ".repeat(room - 1));
        whole.push('\n');
    }
    assert!(
        NativeRecording::read(whole.as_bytes()).is_ok(),
        "a recording at the byte bound reads"
    );
    let lines = whole.lines().count() as u64;
    whole.push('\n');
    assert!(matches!(
        read_error(&whole),
        CodecError::TooLarge { line, limit } if limit == MAX_RECORDING_BYTES && line == lines + 1
    ));
    let selection = r#"{"call":"selection","selection":[0,0]}"#;
    let steps = |count: usize| vec![selection; count].join(",");
    let text = "x".repeat(MAX_STORE_TEXT_BYTES + 1);
    for (case, lock) in [
        (
            "too many calls",
            format!(r#"{{"store":1,"kind":"read","steps":[{}]}}"#, steps(MAX_STORE_STEPS + 1)),
        ),
        (
            "too much text",
            format!(r#"{{"store":1,"kind":"read","opened":{{"text":"{text}","selection":[0,0]}}}}"#),
        ),
        (
            "an edit under a read lock",
            r#"{"store":1,"kind":"read","steps":[{"call":"set_selection","selection":[0,0]}]}"#
                .to_owned(),
        ),
        (
            "an inverted range",
            r#"{"store":1,"kind":"read","steps":[{"call":"text","range":[2,1],"text":""}]}"#
                .to_owned(),
        ),
        (
            "an answer and an error",
            r#"{"store":1,"kind":"read","steps":[{"call":"text","range":[0,0],"text":"","error":"protected"}]}"#
                .to_owned(),
        ),
        (
            "store zero",
            r#"{"store":0,"kind":"read"}"#.to_owned(),
        ),
    ] {
        let recording = format!("{window}\n{{\"row\":\"store_lock\",\"lock\":{lock}}}\n");
        assert!(
            matches!(read_error(&recording), CodecError::Invalid { line: 2, .. }),
            "{case}"
        );
    }
    let focus = r#"{"row":"store_focus","focus":{"store":1,"status":{}}}"#;
    let within = format!(
        r#"{window}
{focus}
{{"row":"store_lock","lock":{{"store":1,"kind":"read","opened":{{"text":"","selection":[0,0]}},"steps":[{}]}}}}
"#,
        steps(MAX_STORE_STEPS)
    );
    assert!(
        NativeRecording::read(within.as_bytes()).is_ok(),
        "a lock at its bounds reads"
    );
}

/// Every case of the native recordings: the checked-in recordings' replay
/// and codec, the capture's own contracts, and the fresh browser and device
/// sessions held against their goldens. Used by the `x11_window` custom
/// harness (`harness = false`); `platform_it` runs each case directly as
/// a `#[test]`.
#[cfg(not(test))]
pub(crate) fn contracts() -> Vec<(&'static str, fn())> {
    let cases: Vec<(&str, fn())> = vec![
        (
            "pulled_device_recordings_replay_to_what_they_delivered",
            pulled_device_recordings_replay_to_what_they_delivered,
        ),
        (
            "win32_pointer_info_recordings_decode_to_their_host_input",
            win32_pointer_info_recordings_decode_to_their_host_input,
        ),
        (
            "win32_direct_manipulation_recording_decodes_to_scroll_and_pinch",
            win32_direct_manipulation_recording_decodes_to_scroll_and_pinch,
        ),
        (
            "appkit_recordings_decode_to_their_host_input",
            appkit_recordings_decode_to_their_host_input,
        ),
        (
            "uikit_recordings_decode_to_their_host_input",
            uikit_recordings_decode_to_their_host_input,
        ),
        (
            "android_recordings_decode_to_their_host_input",
            android_recordings_decode_to_their_host_input,
        ),
        (
            "android_device_recordings_decode_to_their_host_input",
            android_device_recordings_decode_to_their_host_input,
        ),
        (
            "x11_recordings_decode_to_their_host_input",
            x11_recordings_decode_to_their_host_input,
        ),
        (
            "web_recordings_decode_to_their_host_input",
            web_recordings_decode_to_their_host_input,
        ),
        (
            "wayland_recordings_decode_to_their_host_input",
            wayland_recordings_decode_to_their_host_input,
        ),
        (
            "web_bidi_recording_decodes_to_its_host_input",
            web_bidi_recording_decodes_to_its_host_input,
        ),
        (
            "native_recordings_write_back_byte_for_byte",
            native_recordings_write_back_byte_for_byte,
        ),
        (
            "native_recordings_read_through_the_protocol_schema",
            native_recordings_read_through_the_protocol_schema,
        ),
        (
            "an_unknown_native_variant_is_a_typed_error_not_a_skipped_row",
            an_unknown_native_variant_is_a_typed_error_not_a_skipped_row,
        ),
        (
            "a_native_recording_outside_its_format_is_refused",
            a_native_recording_outside_its_format_is_refused,
        ),
        (
            "a_ratio_no_screen_has_is_refused_where_a_recording_holds_it",
            a_ratio_no_screen_has_is_refused_where_a_recording_holds_it,
        ),
        (
            "a_native_recording_past_its_bounds_is_refused",
            a_native_recording_past_its_bounds_is_refused,
        ),
    ];
    let cases = [cases, families::CASES.to_vec()].concat();
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    let cases = [
        cases,
        vec![(
            "browser_sessions_hold_against_their_goldens",
            browser_sessions_hold_against_their_goldens as fn(),
        )],
        capture::CASES.to_vec(),
        families::CAPTURE_CASES.to_vec(),
    ]
    .concat();
    cases
}

/// The recordings a device run pulled
/// into `FLUI_DEVICE_RECORDING_DIR` replay to what the device delivered and
/// hold against their goldens; without a pull there is nothing to hold.
#[cfg_attr(test, test)]
fn pulled_device_recordings_replay_to_what_they_delivered() {
    #[cfg(all(debug_assertions, feature = "native-capture"))]
    {
        let held = capture::hold_pulled_device_recordings();
        eprintln!("DEVICE_RECORDINGS_HELD={held}");
    }
    #[cfg(not(all(debug_assertions, feature = "native-capture")))]
    eprintln!("CANNOT_VERIFY device recordings: needs a debug build with `native-capture`");
}
