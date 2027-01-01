//! Capturing native recordings from live registries (`native-capture`).
//!
//! On a native host, run the backend under [`record`] and write each
//! [`NativeRecording`] it returns with [`NativeRecording::write`]: the
//! journal replays to the input the backend delivered, on any host.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use flui_foundation::geometry::DevicePixelRatio;
use flui_foundation::sync::CrossThreadMutex;
use flui_native::input::assembly::{
    ClickSettings, ContactRegistry, ContactScroll, NativeClock, NativeContact, NativeReading,
    NativeSurface, RawPoint, ReadingAction, ReadingTime, decode,
};
use flui_native::journal::capture::{CaptureGuard, CaptureSource, Captured, capture};
use flui_platform::input::keyboard::Modifiers;
use flui_platform::input::pointer::{
    PointerButton, PointerEvent, PointerKind, ScrollDelta, ScrollInversion, ScrollPrecision,
    ScrollUnit,
};
use flui_platform::{EventTime, PlatformInput};

use super::codec::{Backend, NativeRecording, Row, Stream};
use super::{RECORDINGS, recording};
use flui_native::journal::lines::{Forms, LineSink, StreamLine, capture_lines};
use flui_native::journal::recorder::Recorder;
use flui_protocol::native_recording as wire;

/// Run `session` with a capture installed on this thread, and return its
/// result with the recording of every registry created during it, in
/// creation order; the other streams the session journals are left out.
pub fn record<T>(backend: Backend, session: impl FnOnce() -> T) -> (T, Vec<NativeRecording>) {
    let recorder = Recorder::start(backend);
    let result = session();
    let registries = recorder
        .finish()
        .into_iter()
        .filter(|recording| recording.header.stream == Stream::Registry)
        .collect();
    (result, registries)
}

/// Run `session` with a capture installed on this thread, and return its
/// result with the recording of every window stream opened during it, in
/// opening order, under `privacy`. An injected session types only what its
/// test wrote, so a golden keeps its text: a redacted key would not replay.
pub fn record_windows<T>(
    backend: Backend,
    privacy: flui_native::journal::recorder::Privacy,
    session: impl FnOnce() -> T,
) -> (T, Vec<NativeRecording>) {
    let recorder = Recorder::with_privacy(backend, privacy);
    let result = session();
    let windows = recorder
        .finish()
        .into_iter()
        .filter(|recording| recording.header.stream == Stream::Window)
        .collect();
    (result, windows)
}

/// Where the checked-in recordings live.
const GOLDEN_DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/native_recording");

/// What a rerun of an injected session must reproduce: the replayed
/// transcript in whole device pixels (every scale set to one, so a host at
/// another DPI compares) with each time left out, since the OS stamps each run
/// anew. A pen is placed from its himetric position, which the OS derives from
/// the injected pixel with a rounding that depends on where the window is, so
/// positions are compared at the pixel they were injected at.
pub fn shape(recording: &NativeRecording) -> Vec<String> {
    fn in_device_pixels(reading: &mut NativeReading) {
        reading.scale = DevicePixelRatio::ONE;
        if let Some(position) = &mut reading.position {
            position.x = position.x.round();
            position.y = position.y.round();
        }
    }
    let mut device = recording.clone();
    for row in &mut device.rows {
        match row {
            Row::Reading(reading) => in_device_pixels(reading),
            Row::Batch {
                coalesced,
                predicted,
                current,
            } => {
                for reading in coalesced.iter_mut().chain(predicted).chain([current]) {
                    in_device_pixels(reading);
                }
            }
            Row::Viewport { frame, .. } | Row::ViewportAbandoned { frame } => {
                frame.scale = DevicePixelRatio::ONE;
            }
            Row::Wheel(reading) => reading.scale = DevicePixelRatio::ONE,
            // A scroll step is in logical pixels already, from its contact's
            // position: a rerun on the same device has the same scale.
            Row::Scroll(_)
            | Row::ClickSettings(_)
            | Row::AddDevice { .. }
            | Row::RemoveDevice { .. }
            | Row::CancelSurface { .. }
            | Row::CancelContact { .. }
            | Row::Notice(_)
            | Row::SessionEnd(_)
            | Row::Reopen
            | Row::Ime { .. }
            | Row::Key { .. }
            | Row::Preferences(_)
            | Row::Displays { .. }
            | Row::State { .. }
            | Row::StoreFocus(_)
            | Row::StoreLock { .. }
            | Row::CloseRequest { .. }
            | Row::Closed(_)
            | Row::Cut(_)
            | Row::Gap { .. } => {}
        }
    }
    let mut lines: Vec<String> =
        super::transcript(&device.replay().expect("a registry's recording replays"))
            .iter()
            .map(|line| without_times(line))
            .collect();
    // The system says that a device went when it notices, before or after the next one came:
    // devices that come and go with nothing between them are put in one order.
    for run in lines.chunk_by_mut(|one, next| is_of_a_device(one) && is_of_a_device(next)) {
        run.sort_unstable();
    }
    lines
}

/// Whether `line` says that a device came or went.
fn is_of_a_device(line: &str) -> bool {
    line.starts_with("device")
}

/// `line` with every ` t=<nanoseconds>` written ` t=_`.
fn without_times(line: &str) -> String {
    const TIME: &str = " t=";
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(at) = rest.find(TIME) {
        let (head, tail) = rest.split_at(at + TIME.len());
        out.push_str(head);
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        out.push('_');
        rest = &tail[digits..];
    }
    out.push_str(rest);
    out
}

/// What a rerun of a session on an Android device must reproduce: the
/// replayed events as their grammar, without positions, deltas or times, a
/// run of moves, pan-zoom updates or scroll changes of one pointer counted
/// once. The device batches and resamples moves by its frame timing, so
/// their number and positions differ from run to run; who moved, pressed,
/// hovered, pinched or scrolled, in which order and with which sensor
/// readings at each press, does not.
pub fn grammar(recording: &NativeRecording) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for input in recording.replay().expect("a registry's recording replays") {
        let Some(event) = input.as_pointer() else {
            continue;
        };
        let head = |verb: &str, pointer: &flui_platform::input::pointer::PointerSource| {
            format!("{verb} p{} {:?}", pointer.id.get(), pointer.kind)
        };
        let line = match event {
            PointerEvent::Down(press) => format!(
                "{} {:?}{}",
                head("down", &press.pointer),
                press.button(),
                sensors(&press.sample)
            ),
            PointerEvent::Up(release) => {
                format!("{} {:?}", head("up", &release.pointer), release.button())
            }
            PointerEvent::Move(movement) => {
                format!("{} {:?}", head("move", &movement.pointer), movement.buttons)
            }
            PointerEvent::Enter(signal) => head("enter", &signal.pointer),
            PointerEvent::Leave(signal) => head("leave", &signal.pointer),
            PointerEvent::Cancel(cancel) => {
                format!("{} {:?}", head("cancel", &cancel.pointer), cancel.reason)
            }
            PointerEvent::Scroll(scroll) => format!(
                "{} {:?} {:?}",
                head("scroll", &scroll.pointer),
                scroll.phase,
                scroll.delta.unit()
            ),
            PointerEvent::PanZoom(gesture) => {
                let phase = match gesture.phase {
                    flui_platform::input::pointer::PanZoomPhase::Start => "start",
                    flui_platform::input::pointer::PanZoomPhase::Update(_) => "update",
                    flui_platform::input::pointer::PanZoomPhase::End => "end",
                    flui_platform::input::pointer::PanZoomPhase::Cancelled => "cancelled",
                    _ => "?",
                };
                format!("{} {phase}", head("panzoom", gesture.pointer()))
            }
            PointerEvent::DeviceAdded(change) => format!("device+ {:?}", change.kind),
            PointerEvent::DeviceRemoved(change) => format!("device- {:?}", change.kind),
            other => format!("{other:?}"),
        };
        if lines.last() != Some(&line) {
            lines.push(line);
        }
    }
    lines
}

/// The sensor readings a press carries, to two decimals.
fn sensors(sample: &flui_platform::input::pointer::PointerSample) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    if let Some(pressure) = sample.pressure {
        write!(out, " pressure={:.2}", pressure.get()).expect("BUG: a String accepts writes");
    }
    if let Some(orientation) = sample.orientation {
        write!(
            out,
            " altitude={:.2} azimuth={:.2}",
            orientation.altitude().unwrap_or(f64::NAN),
            orientation.azimuth().unwrap_or(f64::NAN)
        )
        .expect("BUG: a String accepts writes");
    }
    if sample.contact_size.is_some() {
        out.push_str(" size");
    }
    out
}

/// Hold the recording an injected session `name` captured against its
/// checked-in golden `<name>.jsonl`: the two must have the same [`shape`].
///
/// With `FLUI_NATIVE_RECORDING_BLESS` set, the capture replaces the golden
/// instead. With
/// `FLUI_NATIVE_RECORDING_DIR` set, it is also written there, for a reader
/// to diff the rows themselves.
pub fn hold_against_golden(name: &str, fresh: &NativeRecording) {
    hold(name, fresh, shape);
}

/// Hold `fresh` against the golden `<name>.jsonl` by `compare`.
pub fn hold(name: &str, fresh: &NativeRecording, compare: fn(&NativeRecording) -> Vec<String>) {
    let file = format!("{name}.jsonl");
    let write = |directory: &std::path::Path| {
        let path = directory.join(&file);
        let out = std::fs::File::create(&path).expect("create the recording file");
        fresh
            .write(std::io::BufWriter::new(out))
            .expect("write the recording");
        eprintln!("native recording written to {}", path.display());
    };
    if let Some(directory) = std::env::var_os("FLUI_NATIVE_RECORDING_DIR") {
        let directory = std::path::PathBuf::from(directory);
        std::fs::create_dir_all(&directory).expect("create the recording directory");
        write(&directory);
    }
    let golden_dir = std::path::Path::new(GOLDEN_DIR);
    if std::env::var_os("FLUI_NATIVE_RECORDING_BLESS").is_some() {
        write(golden_dir);
        eprintln!("NATIVE_RECORDING_HELD={name}");
        return;
    }
    let text = std::fs::read_to_string(golden_dir.join(&file)).unwrap_or_else(|error| {
        panic!("{name}: no golden to compare with ({error}); record one with --bless")
    });
    let golden = recording(&text);
    let (expected, found) = (compare(&golden), compare(fresh));
    assert!(
        expected == found,
        "{name}: the injected session no longer replays to its golden\n golden: {expected:#?}\n  fresh: {found:#?}"
    );
    eprintln!("{name}: {} events match the golden", found.len());
    eprintln!("NATIVE_RECORDING_HELD={name}");
}

/// Hold the sessions a device run pulled into `FLUI_DEVICE_RECORDING_DIR`:
/// each `<name>.jsonl` must replay
/// through the shared decoder to exactly the pointer events the backend
/// delivered on the device, which the device run wrote beside it as
/// `<name>.delivered.txt` (one `Debug` line each), and then to the shape of
/// its [`grammar`]. Returns how many sessions were held; none without the
/// variable.
pub fn hold_pulled_device_recordings() -> usize {
    let Some(directory) = std::env::var_os("FLUI_DEVICE_RECORDING_DIR") else {
        return 0;
    };
    let mut names: Vec<String> = std::fs::read_dir(&directory)
        .expect("read the pulled recordings")
        .filter_map(|entry| {
            let name = entry.ok()?.file_name().into_string().ok()?;
            Some(name.strip_suffix(".jsonl")?.to_owned())
        })
        .collect();
    names.sort();
    let directory = std::path::PathBuf::from(directory);
    for name in &names {
        let text = std::fs::read_to_string(directory.join(format!("{name}.jsonl")))
            .expect("read a pulled recording");
        let fresh = recording(&text);
        let delivered = std::fs::read_to_string(directory.join(format!("{name}.delivered.txt")))
            .expect("every pulled recording has its delivered events");
        let delivered: Vec<&str> = delivered.lines().collect();
        let replayed: Vec<String> = fresh
            .replay()
            .expect("a registry's recording replays")
            .iter()
            .filter_map(|input| input.as_pointer().map(|event| format!("{event:?}")))
            .collect();
        if let Some(at) = (0..delivered.len().max(replayed.len()))
            .find(|&at| delivered.get(at).copied() != replayed.get(at).map(String::as_str))
        {
            panic!(
                "{name}: the device recording does not replay to what the window delivered: {} delivered, {} replayed, first difference at {at}\n delivered: {:?}\n  replayed: {:?}",
                delivered.len(),
                replayed.len(),
                delivered.get(at),
                replayed.get(at)
            );
        }
        eprintln!(
            "{name}: {} replayed events equal the delivered ones",
            replayed.len()
        );
        hold(name, &fresh, grammar);
    }
    names.len()
}

fn touch(action: ReadingAction, ms: u64) -> NativeReading {
    NativeReading::new(
        NativeContact(7),
        PointerKind::Touch,
        action,
        ReadingTime::epoch(EventTime::from_nanos(ms * 1_000_000)),
    )
    .at_device(10.0, 20.0, DevicePixelRatio::ONE)
}

const PRESS: ReadingAction = ReadingAction::Press(PointerButton::PRIMARY);

/// A registry driven through every call a checked-in recording makes
/// journals exactly that recording: its clock anchors and setup in the
/// header, and every reading, batch, wheel turn, hot-plug, cancel and
/// touchpad viewport call as a row — a viewport's pinch as its viewport
/// call, not as the gesture readings replay derives from it. A capture
/// writes no provenance note. A live capture's journals read the same
/// recording before it ends, as the device probe reads them.
#[cfg_attr(test, test)]
pub fn a_captured_registry_journals_the_recording_it_replays() {
    for (name, text) in RECORDINGS {
        let mut original = recording(text);
        let (_, captured) = record(original.header.backend, || {
            original.replay().expect("a registry's recording replays")
        });
        let recorder = Recorder::start(original.header.backend);
        original.replay().expect("a registry's recording replays");
        let live = recorder.journals().snapshot();
        drop(recorder.finish());
        original.header.provenance = None;
        assert_eq!(captured, [original], "{name}");
        assert_eq!(live, captured, "{name}: read while live");
    }
}

/// A scroll happens where its event says the cursor is, else where its contact
/// last was; a cursor that has not moved yet scrolls as the primary mouse once
/// its event places it. The recording holds the step as one row, written and
/// read back, that replays the same scroll.
#[cfg_attr(test, test)]
pub fn a_scroll_is_recorded_with_the_place_its_event_names() {
    const MOUSE: NativeContact = NativeContact(9);
    let registry = |hovers: bool| {
        let clock = NativeClock::epoch_only();
        let mut registry = ContactRegistry::new(clock).with_reserved_contact(MOUSE);
        if hovers {
            let time = ReadingTime::epoch(EventTime::from_nanos(1));
            let hover = NativeReading::new(MOUSE, PointerKind::Mouse, ReadingAction::Move, time)
                .at_device(10.0, 20.0, DevicePixelRatio::ONE);
            decode(&mut registry, &hover).expect("valid");
        }
        registry
    };
    let step = |position| ContactScroll {
        surface: NativeSurface(0),
        device: None,
        contact: MOUSE,
        position,
        phase: None,
        delta: ScrollDelta::try_new(ScrollUnit::Lines, 0.0, 3.0).expect("finite"),
        precision: ScrollPrecision::Notched,
        inversion: ScrollInversion::Unknown,
        time: EventTime::from_nanos(2),
        modifiers: Modifiers::NONE,
    };
    // The pointer and the place of the scroll among `inputs`.
    let scrolled = |inputs: &[PlatformInput]| {
        inputs.iter().find_map(|input| match input.as_pointer()? {
            PointerEvent::Scroll(scroll) => {
                let at = scroll.position.get();
                Some((
                    scroll.pointer.id.get().get(),
                    scroll.pointer.kind,
                    at.x,
                    at.y,
                ))
            }
            _ => None,
        })
    };
    let mouse = |x: f64, y: f64| Some((1_u64, PointerKind::Mouse, x, y));
    let named = Some(RawPoint { x: 30.0, y: 40.0 });
    let unreadable = Some(RawPoint {
        x: f64::NAN,
        y: 40.0,
    });
    for (case, hovers, position, expected) in [
        ("the event's place", true, named, mouse(30.0, 40.0)),
        ("no place named", true, None, mouse(10.0, 20.0)),
        ("no cursor yet", false, named, mouse(30.0, 40.0)),
        ("neither", false, None, None),
        (
            "a place that is not finite",
            true,
            unreadable,
            mouse(10.0, 20.0),
        ),
    ] {
        let (input, recorded) =
            record(Backend::AppKit, || registry(hovers).scroll(&step(position)));
        assert_eq!(scrolled(input.as_slice()), expected, "{case}");
        let mut text = Vec::new();
        recorded[0].write(&mut text).expect("a recording writes");
        let read = NativeRecording::read(text.as_slice()).expect("what was written reads");
        let replayed = read.replay().expect("a registry's recording replays");
        assert_eq!(scrolled(&replayed), expected, "{case}: replayed");
    }
}

/// A key pressed between two clicks is no row of a registry's recording, and the replay names the
/// second click as the window did.
///
/// Red-check: mint the press of a key from `ContactRegistry::presses`, and the second click of the
/// replay is named by the id the key took.
/// ```diff
/// src/input/assembly/registry.rs
/// -self.key_presses.next().ok()
/// +self.presses.next().ok()
/// ```
#[cfg_attr(test, test)]
pub fn a_key_between_two_clicks_leaves_the_replay_their_names() {
    let presses = |events: &[PlatformInput]| -> Vec<_> {
        let pointers = events.iter().filter_map(PlatformInput::as_pointer);
        pointers
            .filter_map(|event| match event {
                PointerEvent::Down(down) => down.press(),
                _ => None,
            })
            .collect()
    };
    let (delivered, captured) = record(Backend::Win32, || {
        let mut registry = ContactRegistry::new(NativeClock::epoch_only());
        let mut events = decode(&mut registry, &touch(PRESS, 1)).expect("valid");
        events.extend(
            decode(
                &mut registry,
                &touch(ReadingAction::Release(PointerButton::PRIMARY), 2),
            )
            .expect("valid"),
        );
        let key = registry.key_pressed().expect("a fresh registry");
        events.extend(decode(&mut registry, &touch(PRESS, 3)).expect("valid"));
        assert!(!presses(&events).contains(&key), "a key is named apart");
        events
    });
    let replayed = captured[0]
        .replay()
        .expect("a registry's recording replays");
    assert_eq!(presses(&delivered).len(), 2);
    assert_eq!(presses(&replayed), presses(&delivered));
}

/// The click thresholds an OS gives again unchanged, as Windows does on every settings
/// message, are journaled once; ones that differ are a row.
#[cfg_attr(test, test)]
pub fn click_thresholds_read_again_unchanged_are_journaled_once() {
    let settings = |ms: u64| {
        Some(ClickSettings {
            interval: Duration::from_millis(ms),
            area: (4.0, 4.0),
        })
    };
    let ((), captured) = record(Backend::Win32, || {
        let mut registry = ContactRegistry::new(NativeClock::epoch_only());
        registry.set_click_settings(settings(500));
        decode(&mut registry, &touch(PRESS, 1)).expect("valid");
        for ms in [500, 500, 300, 300, 500] {
            registry.set_click_settings(settings(ms));
        }
    });
    let [recording] = &captured[..] else {
        panic!("one registry: {captured:?}");
    };
    assert_eq!(recording.header.click_settings, settings(500));
    assert_eq!(
        recording.rows[1..],
        [
            Row::ClickSettings(settings(300)),
            Row::ClickSettings(settings(500)),
        ]
    );
}

/// A registry reports to the capture installed when it was created, for as
/// long as that capture's guard lives; a stale guard does not uninstall a
/// newer capture.
#[cfg_attr(test, test)]
pub fn a_registry_reports_to_its_own_capture_while_it_lives() {
    let calls: Arc<CrossThreadMutex<Vec<(u8, u32)>>> = Arc::default();
    let sink = |name: u8| {
        let calls = Arc::clone(&calls);
        move |source: CaptureSource, call: Captured<'_>| {
            if matches!(call, Captured::Reading(_)) {
                calls.lock().push((name, source.0));
            }
        }
    };
    let first = capture(sink(1));
    let mut early = ContactRegistry::new(NativeClock::epoch_only());
    let second = capture(sink(2));
    let mut late = ContactRegistry::new(NativeClock::epoch_only());
    decode(&mut early, &touch(PRESS, 1)).expect("valid");
    decode(&mut late, &touch(PRESS, 2)).expect("valid");
    drop(first);
    let mut after_stale_drop = ContactRegistry::new(NativeClock::epoch_only());
    decode(&mut early, &touch(ReadingAction::Move, 3)).expect("valid");
    decode(&mut after_stale_drop, &touch(PRESS, 4)).expect("valid");
    drop(second);
    let mut uncaptured = ContactRegistry::new(NativeClock::epoch_only());
    decode(&mut late, &touch(ReadingAction::Move, 5)).expect("valid");
    decode(&mut uncaptured, &touch(PRESS, 6)).expect("valid");
    assert_eq!(*calls.lock(), [(1, 0), (2, 0), (2, 1)]);
}

/// A sink that panics is dropped and its capture ends, and the registry is
/// left as if the call had not been made.
#[cfg_attr(test, test)]
pub fn a_panicking_sink_ends_its_capture_and_leaves_the_registry_unchanged() {
    struct Dropped(Arc<AtomicBool>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let dropped = Arc::new(AtomicBool::new(false));
    let calls = Arc::new(AtomicUsize::new(0));
    let (flag, count) = (Dropped(Arc::clone(&dropped)), Arc::clone(&calls));
    let guard = capture(move |_, call| {
        let _owned = &flag;
        count.fetch_add(1, Ordering::Relaxed);
        assert!(
            !matches!(call, Captured::Reading(_)),
            "the sink refuses readings"
        );
    });
    let mut registry = ContactRegistry::new(NativeClock::epoch_only());
    let failed = flui_foundation::panic::catch(|| decode(&mut registry, &touch(PRESS, 1)));
    assert!(failed.is_err(), "the sink's panic propagates");
    assert!(
        dropped.load(Ordering::Relaxed),
        "the panicking sink is dropped, not kept"
    );
    let events = decode(&mut registry, &touch(PRESS, 2)).expect("valid");
    assert_eq!(events.len(), 1, "the press was never committed: {events:?}");
    assert_eq!(
        calls.load(Ordering::Relaxed),
        2,
        "the start and the refused reading only"
    );
    drop(guard);
}

/// A sink may release its own capture, or install a replacement, from inside
/// a call: the release ends the capture after that call, and the replacement
/// takes only registries created after it.
#[cfg_attr(test, test)]
pub fn a_sink_may_release_or_replace_its_capture_from_inside_a_call() {
    let held: Arc<CrossThreadMutex<Option<CaptureGuard>>> = Arc::default();
    let replacement: Arc<CrossThreadMutex<Option<CaptureGuard>>> = Arc::default();
    let calls: Arc<CrossThreadMutex<Vec<(u8, u32)>>> = Arc::default();
    let (owner, swap, log) = (
        Arc::clone(&held),
        Arc::clone(&replacement),
        Arc::clone(&calls),
    );
    *held.lock() = Some(capture(move |source, call| {
        if !matches!(call, Captured::Reading(_)) {
            return;
        }
        log.lock().push((1, source.0));
        let log = Arc::clone(&log);
        *swap.lock() = Some(capture(move |source, call| {
            if matches!(call, Captured::Reading(_)) {
                log.lock().push((2, source.0));
            }
        }));
        drop(owner.lock().take());
    }));
    let mut first = ContactRegistry::new(NativeClock::epoch_only());
    decode(&mut first, &touch(PRESS, 1)).expect("valid");
    assert!(held.lock().is_none(), "the sink released its own capture");
    decode(&mut first, &touch(ReadingAction::Move, 2)).expect("valid");
    let mut second = ContactRegistry::new(NativeClock::epoch_only());
    decode(&mut second, &touch(PRESS, 3)).expect("valid");
    assert_eq!(*calls.lock(), [(1, 0), (2, 0)]);
    drop(replacement.lock().take());
}

/// The capture rows of `native_recording_contracts`.
/// What a line sink was handed: each line with its stream, whether it was a setup line, and its
/// two forms.
#[derive(Default)]
struct Seen {
    wants: Forms,
    lines: Vec<(u32, bool, Option<wire::Line>, Option<wire::Line>)>,
    lost: Vec<u32>,
}

#[derive(Clone)]
struct Shared(Arc<CrossThreadMutex<Seen>>);

impl LineSink for Shared {
    fn wants(&self) -> Forms {
        self.0.lock().wants
    }

    fn line(&mut self, line: StreamLine<'_>) {
        self.0.lock().lines.push((
            line.stream,
            line.setup,
            line.kept.cloned(),
            line.redacted.cloned(),
        ));
    }

    fn lost(&mut self, stream: u32) {
        self.0.lock().lost.push(stream);
    }
}

/// A line capture hands each stream's header once its setup is done, then each row as the
/// wire holds it: what the recorder writes, in the forms the sink asks for. A header and a
/// setup row come in both forms whatever it asks, and a row nobody asks for is not sent.
#[cfg_attr(test, test)]
pub fn a_line_capture_sends_each_stream_s_header_then_its_rows_in_the_forms_asked() {
    for (name, text) in RECORDINGS {
        let original = recording(text);
        for wants in [
            Forms {
                kept: true,
                redacted: false,
            },
            Forms::default(),
        ] {
            let shared = Shared(Arc::new(CrossThreadMutex::new(Seen {
                wants,
                ..Seen::default()
            })));
            let capture = capture_lines(original.header.backend, shared.clone());
            original.replay().expect("a registry's recording replays");
            drop(capture);
            let seen = std::mem::take(&mut *shared.0.lock());
            assert!(seen.lost.is_empty(), "{name}: {:?}", seen.lost);

            let mut header = original.header.clone();
            header.provenance = None;
            let header = wire::Line::Header(Box::new(header.to_wire().expect("mirrored")));
            let mut expected = vec![(0, true, Some(header.clone()), Some(header))];
            for row in &original.rows {
                let setup = matches!(
                    row,
                    Row::AddDevice { .. } | Row::RemoveDevice { .. } | Row::ClickSettings(_)
                );
                let line = wire::Line::Row(Box::new(row.to_wire().expect("mirrored")));
                if setup {
                    expected.push((0, true, Some(line.clone()), Some(line)));
                } else if wants.kept {
                    expected.push((0, false, Some(line), None));
                }
            }
            if original.rows.is_empty() {
                expected.clear();
            }
            assert_eq!(seen.lines, expected, "{name}, wanting {wants:?}");
        }
    }
}

#[cfg(not(test))]
pub const CASES: [(&str, fn()); 8] = [
    (
        "a_line_capture_sends_each_stream_s_header_then_its_rows_in_the_forms_asked",
        a_line_capture_sends_each_stream_s_header_then_its_rows_in_the_forms_asked,
    ),
    (
        "a_captured_registry_journals_the_recording_it_replays",
        a_captured_registry_journals_the_recording_it_replays,
    ),
    (
        "a_scroll_is_recorded_with_the_place_its_event_names",
        a_scroll_is_recorded_with_the_place_its_event_names,
    ),
    (
        "a_key_between_two_clicks_leaves_the_replay_their_names",
        a_key_between_two_clicks_leaves_the_replay_their_names,
    ),
    (
        "click_thresholds_read_again_unchanged_are_journaled_once",
        click_thresholds_read_again_unchanged_are_journaled_once,
    ),
    (
        "a_registry_reports_to_its_own_capture_while_it_lives",
        a_registry_reports_to_its_own_capture_while_it_lives,
    ),
    (
        "a_panicking_sink_ends_its_capture_and_leaves_the_registry_unchanged",
        a_panicking_sink_ends_its_capture_and_leaves_the_registry_unchanged,
    ),
    (
        "a_sink_may_release_or_replace_its_capture_from_inside_a_call",
        a_sink_may_release_or_replace_its_capture_from_inside_a_call,
    ),
];
