//! The file of a time line: read back as it was written, and drawn right by a viewer that knows
//! only the times (ADR-0625).

use std::fs;
use std::sync::Arc;

use flui_driver::Error;
use flui_driver::protocol::act::JournalSpan;
use flui_driver::protocol::events::{Event, FrameEvent, FrameRaster, GapEvent, InputEvent};
use flui_driver::protocol::input::{DeviceClass, InputKind, JournalEntry};
use flui_driver::protocol::perf::BudgetSource;
use flui_driver::protocol::timeline::{
    FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry, WorkKind,
    WorkSubject,
};
use flui_driver::protocol::tree::WindowId;
use flui_driver::time_line::{Input, Segment, TimeLine};
use serde_json::Value;

fn window() -> WindowId {
    WindowId::nth(3).expect("a window")
}

/// The work of a segment: when it began, how long it took, what it was, how deep and of what.
type Work<'a> = &'a [(u64, f64, WorkKind, u8, u64)];

fn entry(segment: u64, last: bool, work: Work<'_>) -> WorkEntry {
    let mut entry = WorkEntry::new(segment, segment, last);
    for &(began, spent, kind, depth, subject) in work {
        entry.push(began, spent, kind, depth, subject);
    }
    entry
}

/// A time line that was told `entries`.
fn worked(entries: Vec<WorkEntry>) -> TimeLine {
    let mut read = TimeLine::of(window());
    let mut answer = Timeline::new(500);
    answer.work = entries;
    read.take(TimelineJournal::Work, answer);
    read
}

/// Pieces of work shorter than the microsecond the app tells their beginnings in.
const SMALL: Work<'_> = &[
    (10, 0.3, WorkKind::Build, 2, 2),
    (10, 0.2, WorkKind::Build, 2, 3),
    (10, 0.6, WorkKind::Build, 1, 4),
    (11, 1.4, WorkKind::Layout, 2, 5),
    (10, 2.0, WorkKind::Layout, 1, 6),
    (13, 0.0, WorkKind::Unknown, 1, 7),
    (13, 0.5, WorkKind::Paint, 1, 8),
    (10, 4.9, WorkKind::Phase, 0, 1),
];

/// A time line with everything one can hold.
fn full() -> TimeLine {
    let mut first = entry(1, true, SMALL);
    first.lost = 7;
    first.heap_bytes = Some(1 << 33);
    // One that nothing holds for as deep as the app counts, and one with its end untold.
    let deep: Work<'_> = &[
        (2_000, 1.0, WorkKind::Paint, 255, 9),
        (2_000, 2.5, WorkKind::Paint, 255, 9),
    ];
    let mut read = worked(vec![first, entry(2, false, deep), entry(4, true, &[])]);

    let mut answer = Timeline::new(500);
    answer.subjects = vec![
        WorkSubject::new(1, "frame", None),
        WorkSubject::new(2, "Text", Some("src/a \"b\".rs:3:5".to_owned())),
        WorkSubject::new(3, "Padding<\u{43f}\u{43e}\u{43b}\u{435}>", None),
    ];
    answer.dropped = 4;
    read.take(TimelineJournal::Subjects, answer);

    let mut submitted = FrameFact::new(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(1);
    let mut settled = FrameFact::new(2, FrameFactKind::Settled, 40);
    settled.frame = Some(12);
    let steps = |seq, kind, name: &str, began, spent| {
        let mut fact = FrameFact::new(seq, kind, 40);
        fact.spans = vec![TimedSpan::new(name, began, spent)];
        fact
    };
    let mut passes = steps(4, FrameFactKind::Passes, "main pass", 60, 5);
    passes.complete = Some(false);
    let mut answer = Timeline::new(500);
    answer.frames = vec![
        submitted,
        settled,
        steps(3, FrameFactKind::Steps, "encode", 20, 30),
        passes,
        steps(5, FrameFactKind::Steps, "encode", 90, 3),
    ];
    read.take(TimelineJournal::Frames, answer);

    // Facts were lost before this one, so nobody knows whether segment 2 presented anything.
    let mut submitted = FrameFact::new(8, FrameFactKind::Submitted, 41);
    submitted.segment = Some(4);
    let mut answer = Timeline::new(500);
    answer.period_us = Some(16_667);
    answer.frames = vec![submitted];
    answer.dropped = 2;
    read.take(TimelineJournal::Frames, answer);

    let input = |seq, device, kind, time_us| {
        let entry = JournalEntry::new(seq, device, kind, time_us);
        Event::InputEntryAdded(InputEvent::new(window(), entry))
    };
    // It came before the time line was made, and is none of it.
    read.tell(&input(1, DeviceClass::Mouse, InputKind::PointerMove, 400));
    read.tell(&input(2, DeviceClass::Mouse, InputKind::Scroll, 505));
    read.tell(&input(3, DeviceClass::Keyboard, InputKind::KeyDown, 700));
    let mut frame = FrameEvent::new(window(), 12, true);
    frame.inputs = Some(JournalSpan { from: 1, to: 2 });
    let mut raster = FrameRaster::new(100, 0);
    raster.gpu_memory_bytes = Some(64 << 20);
    frame.raster = Some(raster);
    read.tell(&Event::WindowFrame(Box::new(frame)));
    read.tell(&Event::EventsGap(GapEvent::new(3)));
    read
}

/// `read` written to a file and opened from it.
fn reopened(read: &TimeLine) -> TimeLine {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("saved.json");
    fs::write(&path, read.to_file()).expect("it is written");
    TimeLine::open(&path).expect("it reads")
}

#[test]
fn a_saved_time_line_reads_back_as_it_was_written() {
    let read = full();
    let opened = reopened(&read);

    let segments = |read: &TimeLine| -> Vec<Arc<Segment>> { read.segments().cloned().collect() };
    assert_eq!(segments(&opened), segments(&read));
    let inputs = |read: &TimeLine| -> Vec<Input> { read.inputs().collect() };
    assert_eq!(inputs(&read).len(), 2, "the fixture has inputs");
    assert_eq!(inputs(&opened), inputs(&read));
    // Those of 4 and on were never learned.
    for number in 1..=9 {
        assert_eq!(opened.subject(number), read.subject(number), "{number}");
    }
    assert_eq!(opened.window(), read.window());
    assert_eq!(opened.origin_us(), read.origin_us());
    assert_eq!((opened.dropped(), opened.untold()), (6, 3));
    assert_eq!(opened.budget_us(), (16_667.0, BudgetSource::Display));

    // The fixture holds what the sheet shows of a frame.
    let first = &segments(&read)[0];
    assert_eq!((first.frame, first.steps.len()), (Some(12), 3));
    assert_eq!(first.gpu_memory_bytes, Some(64 << 20));
    assert_eq!((first.sets, first.lacks_passes), ([2, 1], true));
    assert!(segments(&read)[1].may_have_been_submitted);
}

/// The events of the owners' work in the file of `read`: each one's name, and from when to when
/// it is drawn.
fn drawn(read: &TimeLine) -> Vec<(String, f64, f64)> {
    let file: Value = serde_json::from_slice(&read.to_file()).expect("the file is JSON");
    let events = file["traceEvents"].as_array().expect("events").iter();
    let work = events.filter(|event| event["args"]["nth"].is_u64());
    work.map(|event| {
        let (ts, dur) = (event["ts"].as_f64(), event["dur"].as_f64());
        let (ts, dur) = ts.zip(dur).expect("times");
        (event["name"].to_string(), ts, ts + dur)
    })
    .collect()
}

/// A viewer nests the events of a track by their times alone. The app tells beginnings in whole
/// microseconds, so several small pieces of work begin at one: each is drawn after the one before
/// it, and within the one that held it.
///
/// Red-check: draw a bar from the microsecond it began in.
/// ```diff
/// src/time_line/file.rs
/// -        let began = began.clamp(from.min(latest), latest);
/// +        let began = began.min(latest);
/// ```
#[test]
fn small_pieces_of_work_are_drawn_one_after_another_in_what_held_them() {
    let read = worked(vec![
        entry(1, true, SMALL),
        entry(2, true, &[(14, 2.0, WorkKind::Phase, 0, 1)]),
    ]);
    let told: Vec<(f64, f64)> = (drawn(&read).iter())
        .map(|(_, from, to)| (*from, *to))
        .collect();
    let expected = [
        // The phase, then in it the build with its two and the layout with its one, which is cut
        // where the layout ends.
        (10.0, 14.9),
        (10.0, 10.6),
        (10.0, 10.3),
        (10.3, 10.5),
        (10.6, 12.6),
        (11.0, 12.4),
        // One that took no time has one, or a viewer would put it into the next.
        (13.0, 13.001),
        (13.001, 13.501),
        // The next segment began in the microsecond this one ended in.
        (14.9, 16.9),
    ];
    assert_eq!(told.len(), expected.len());
    for (told, expected) in told.iter().zip(expected) {
        let is_near = (told.0 - expected.0).abs() < 1e-6 && (told.1 - expected.1).abs() < 1e-6;
        assert!(is_near, "{told:?} and not {expected:?}");
    }
}

/// Why the file `told` is not read.
fn refused(told: &[u8]) -> String {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("saved.json");
    fs::write(&path, told).expect("it is written");
    match TimeLine::open(&path) {
        Err(Error::Unreadable { message, .. }) => message,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_file_that_is_no_time_line_says_what_it_is() {
    let saved = String::from_utf8(full().to_file()).expect("the file is text");
    assert!(refused(b"{\"traceEvents\":[]}").starts_with("it is no time line"));
    assert!(refused(&saved.as_bytes()[..saved.len() / 2]).starts_with("it is damaged"));
    let later = saved.replacen("\"flui_time_line\":1", "\"flui_time_line\":2", 1);
    assert!(refused(later.as_bytes()).starts_with("its form is 2"));
    let backwards = saved.replacen("\"ts\":20.0,\"dur\":30.0", "\"ts\":-20.0,\"dur\":30.0", 1);
    assert_ne!(backwards, saved, "the raster's step is in the file");
    let why = refused(backwards.as_bytes());
    assert!(
        why.starts_with("it is damaged: the event `encode`: -20 is no time"),
        "{why}"
    );
}

/// A file past any time line is refused by its length, before a byte of it is read.
#[test]
fn a_file_larger_than_any_time_line_is_not_read() {
    let dir = tempfile::tempdir().expect("a directory");
    let path = dir.path().join("saved.json");
    let file = fs::File::create(&path).expect("a file");
    file.set_len(512 * 1024 * 1024 + 1).expect("a length");
    assert!(matches!(
        TimeLine::open(&path),
        Err(Error::Unreadable { .. })
    ));
}

/// Times past any clock are an app's mistake, and no reason to lose what else was recorded.
#[test]
fn work_at_the_end_of_time_is_written() {
    let last = u64::MAX;
    let read = worked(vec![
        entry(1, true, &[(last, f64::MAX, WorkKind::Phase, 0, 1)]),
        entry(
            2,
            true,
            &[
                (last, 1.0, WorkKind::Build, 1, 2),
                (last, 1.0, WorkKind::Phase, 0, 1),
            ],
        ),
    ]);
    assert_eq!(drawn(&read).len(), 3);
    let segments = |read: &TimeLine| -> Vec<Arc<Segment>> { read.segments().cloned().collect() };
    assert_eq!(segments(&reopened(&read)), segments(&read));
}

/// The engine's steps are told in whole microseconds too, and several take less than one.
#[test]
fn small_steps_of_the_engine_are_drawn_one_after_another() {
    let mut read = worked(vec![entry(1, true, SMALL)]);
    let mut submitted = FrameFact::new(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(1);
    let mut steps = FrameFact::new(2, FrameFactKind::Steps, 40);
    steps.spans = vec![
        TimedSpan::new("plan", 20, 0),
        TimedSpan::new("encode", 20, 5),
        TimedSpan::new("present", 25, 0),
    ];
    let mut answer = Timeline::new(500);
    answer.frames = vec![submitted, steps];
    read.take(TimelineJournal::Frames, answer);

    // Facts were lost before this one, so nobody knows whether segment 2 presented anything.
    let mut submitted = FrameFact::new(8, FrameFactKind::Submitted, 41);
    submitted.segment = Some(4);
    let mut answer = Timeline::new(500);
    answer.period_us = Some(16_667);
    answer.frames = vec![submitted];
    answer.dropped = 2;
    read.take(TimelineJournal::Frames, answer);

    let file: Value = serde_json::from_slice(&read.to_file()).expect("the file is JSON");
    let events = file["traceEvents"].as_array().expect("events").iter();
    let steps: Vec<_> = events
        .filter(|event| event["cat"] == "raster")
        .map(|event| (event["ts"].as_f64(), event["dur"].as_f64()))
        .collect();
    let expected = [(20.0, 0.001), (20.001, 5.0), (25.001, 0.001)];
    assert_eq!(steps, expected.map(|(ts, dur)| (Some(ts), Some(dur))));
}
