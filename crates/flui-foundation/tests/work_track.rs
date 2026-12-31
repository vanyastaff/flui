//! A `WorkTrack` keeps the work of a window's owners in the order it ran, closes it as entries that
//! never change, and gives its memory back by whole entries (ADR-0603 §2 and §3).

use std::any::TypeId;
use std::panic::{AssertUnwindSafe, catch_unwind};

use flui_foundation::work_track::{ENTRY_EVENTS, SubjectId, SubjectKey, WorkKind, WorkTrack};
use web_time::{Duration, Instant};

/// A subject of the track, by a name.
fn phase(track: &WorkTrack, name: &'static str) -> SubjectId {
    track.subject(SubjectKey::Phase(name), name, None)
}

/// Writes `count` events of work that took no time.
fn write(track: &WorkTrack, subject: SubjectId, count: usize) {
    let now = Instant::now();
    for _ in 0..count {
        track.record(WorkKind::Build, subject, now, Duration::ZERO);
    }
}

#[test]
fn an_event_holds_when_it_began_how_long_it_took_and_its_nesting() {
    let track = WorkTrack::new(0);
    let subject = phase(&track, "layout");
    let began = track.origin() + Duration::from_micros(1500);
    {
        let _outer = track.open(WorkKind::Layout, subject);
        track.record(WorkKind::Build, subject, began, Duration::from_nanos(2550));
    }
    track.end_segment(Some(4096));

    let read = track.read_work(0, 8, ENTRY_EVENTS);
    let [entry] = read.entries.as_slice() else {
        panic!("one segment is one entry: {read:?}");
    };
    assert_eq!((entry.seq, entry.segment, entry.is_last), (1, 1, true));
    assert_eq!(entry.heap_bytes, Some(4096));
    let [inner, outer] = entry.events.as_slice() else {
        panic!("the inner event is written first, as its work ends first: {entry:?}");
    };
    assert_eq!(inner.began_us(), 1500);
    assert_eq!(inner.spent_100ns(), 25, "2550 ns is 25 units of 100 ns");
    assert_eq!((inner.kind(), inner.depth()), (WorkKind::Build, 1));
    assert_eq!((outer.kind(), outer.depth()), (WorkKind::Layout, 0));
}

#[test]
fn a_subject_keeps_its_index() {
    let track = WorkTrack::new(0);
    let layout = phase(&track, "layout");
    let a_type = track.subject(
        SubjectKey::Type(TypeId::of::<u8>(), None),
        "u8",
        Some(std::panic::Location::caller()),
    );
    assert_ne!(layout, a_type);
    assert_eq!(phase(&track, "layout"), layout);
    assert_eq!(
        track.subject(SubjectKey::Type(TypeId::of::<u8>(), None), "other", None),
        a_type,
        "the key names the subject, and the first name stays"
    );

    let subjects = track.read_subjects(0, 8);
    assert_eq!(subjects.len(), 2);
    assert_eq!(subjects[0].name, "layout");
    assert_eq!(subjects[1].name, "u8");
    assert!(subjects[1].created_at.is_some());
    assert_eq!(track.read_subjects(1, 8), subjects[1..]);
    assert_eq!(track.read_subjects(0, 1), subjects[..1]);
}

#[test]
fn a_long_segment_is_closed_as_several_entries() {
    let track = WorkTrack::new(4 * ENTRY_EVENTS);
    let subject = phase(&track, "build");
    write(&track, subject, ENTRY_EVENTS + 3);
    assert_eq!(track.end_segment(None), 1);
    write(&track, subject, 2);
    assert_eq!(track.end_segment(Some(7)), 2);

    let read = track.read_work(0, 8, usize::MAX);
    let shape: Vec<_> = read
        .entries
        .iter()
        .map(|entry| (entry.seq, entry.segment, entry.is_last, entry.events.len()))
        .collect();
    assert_eq!(
        shape,
        [
            (1, 1, false, ENTRY_EVENTS),
            (2, 1, true, 3),
            (3, 2, true, 2)
        ]
    );
    assert_eq!(read.entries[1].heap_bytes, None);
    assert_eq!(read.entries[2].heap_bytes, Some(7));
}

#[test]
fn a_segment_that_wrote_nothing_has_its_entry() {
    let track = WorkTrack::new(0);
    assert_eq!(track.end_segment(None), 1);
    let read = track.read_work(0, 8, ENTRY_EVENTS);
    assert_eq!(read.entries.len(), 1);
    assert_eq!(read.entries[0].events.len(), 0);
    assert!(read.entries[0].is_last);
}

#[test]
fn a_read_asked_twice_answers_the_same_and_moves_on_by_the_last_seq() {
    let track = WorkTrack::new(0);
    let subject = phase(&track, "paint");
    for events in [3, 5, 7] {
        write(&track, subject, events);
        track.end_segment(None);
    }

    let first = track.read_work(0, 2, ENTRY_EVENTS);
    assert_eq!(first, track.read_work(0, 2, ENTRY_EVENTS));
    assert_eq!(first.entries.len(), 2);
    let next = track.read_work(first.entries[1].seq, 2, ENTRY_EVENTS);
    assert_eq!(next.entries.len(), 1);
    assert_eq!(next.entries[0].events.len(), 7);
    assert_eq!(track.read_work(3, 2, ENTRY_EVENTS).entries.len(), 0);
}

#[test]
fn an_answer_is_cut_at_a_whole_entry_and_always_moves_on() {
    let track = WorkTrack::new(0);
    let subject = phase(&track, "paint");
    for events in [6, 6, 6] {
        write(&track, subject, events);
        track.end_segment(None);
    }
    assert_eq!(track.read_work(0, 8, 12).entries.len(), 2);
    assert!(track.read_work(0, 8, 12).has_more, "the third was left");
    assert!(track.read_work(0, 2, 18).has_more, "the third was left");
    assert!(
        !track.read_work(1, 2, 12).has_more,
        "these are the last two"
    );
    assert_eq!(track.read_work(0, 8, 11).entries.len(), 1);
    assert_eq!(
        track.read_work(0, 8, 1).entries.len(),
        1,
        "an entry larger than the budget is still answered, alone"
    );
}

#[test]
fn a_full_ring_drops_the_oldest_segment_whole() {
    let capacity = 2 * ENTRY_EVENTS;
    let track = WorkTrack::new(capacity);
    let subject = phase(&track, "build");
    write(&track, subject, 10);
    track.end_segment(None);
    write(&track, subject, capacity - 10);
    track.end_segment(None);
    assert_eq!(track.read_work(0, 8, usize::MAX).dropped, 0);

    // One more event needs the first entry's memory: all ten of its events go.
    write(&track, subject, 1);
    track.end_segment(None);
    let read = track.read_work(0, 8, usize::MAX);
    assert_eq!(read.dropped, 1);
    let seqs: Vec<_> = read.entries.iter().map(|entry| entry.seq).collect();
    assert_eq!(seqs, [2, 3, 4]);
    let events: usize = read.entries.iter().map(|entry| entry.events.len()).sum();
    assert_eq!(events, capacity - 10 + 1);
    assert_eq!(track.read_work(2, 8, usize::MAX).dropped, 0);
}

#[test]
fn a_segment_that_outruns_the_ring_says_what_it_lost() {
    let capacity = 2 * ENTRY_EVENTS;
    let track = WorkTrack::new(capacity);
    let subject = phase(&track, "build");
    write(&track, subject, capacity + 5);
    track.end_segment(None);
    let read = track.read_work(0, 8, usize::MAX);
    assert_eq!(read.entries[0].lost, 5);
    let events: usize = read.entries.iter().map(|entry| entry.events.len()).sum();
    assert_eq!(events, capacity);
}

#[test]
fn an_event_open_at_a_panic_is_written() {
    let track = WorkTrack::new(0);
    let subject = phase(&track, "layout");
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        let _open = track.open(WorkKind::Layout, subject);
        panic!("a layout that panics");
    }));
    assert!(unwound.is_err());
    // The next event is at the top again.
    drop(track.open(WorkKind::Paint, subject));
    track.end_segment(None);
    let read = track.read_work(0, 8, ENTRY_EVENTS);
    let kinds: Vec<_> = read.entries[0]
        .events
        .iter()
        .map(|event| (event.kind(), event.depth()))
        .collect();
    assert_eq!(kinds, [(WorkKind::Layout, 0), (WorkKind::Paint, 0)]);
}

/// The oldest segment is the first a read answers, and the next one while there is none.
#[test]
fn the_oldest_segment_is_the_first_that_is_read() {
    let track = WorkTrack::new(0);
    assert_eq!(track.oldest_segment(), 1);
    let subject = phase(&track, "layout");
    for _ in 0..5 {
        for _ in 0..ENTRY_EVENTS {
            drop(track.open(WorkKind::Layout, subject));
        }
        track.end_segment(None);
    }
    let read = track.read_work(0, 1, usize::MAX);
    assert_eq!(read.entries[0].segment, 4);
    assert_eq!(track.oldest_segment(), 4);
}
