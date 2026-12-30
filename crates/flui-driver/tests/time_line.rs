//! A client's time line: the journals of `perf.read` joined into segments (ADR-0603).

use flui_driver::protocol::timeline::{
    FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry, WorkKind,
};
use flui_driver::protocol::tree::WindowId;
use std::sync::Arc;

use flui_driver::time_line::{KEPT_EVENTS, Lane, SEGMENT_STEPS, Segment, TimeLine};

fn window() -> WindowId {
    WindowId::nth(1).expect("a window")
}

fn segments(work: &TimeLine) -> Vec<Arc<Segment>> {
    work.segments().cloned().collect()
}
fn entry(seq: u64, segment: u64, last: bool, events: &[(u64, f64, WorkKind, u8)]) -> WorkEntry {
    let mut entry = WorkEntry::new(seq, segment, last);
    for &(began, spent, kind, depth) in events {
        entry.push(began, spent, kind, depth, 1);
    }
    entry
}

fn of_work(entries: Vec<WorkEntry>) -> Timeline {
    let mut answer = Timeline::new(500);
    answer.work = entries;
    answer
}

fn of_frames(facts: Vec<FrameFact>) -> Timeline {
    let mut answer = Timeline::new(500);
    answer.frames = facts;
    answer
}

fn fact(seq: u64, kind: FrameFactKind, epoch: u64) -> FrameFact {
    FrameFact::new(seq, kind, epoch)
}

/// Entries of one segment are one segment, whole once its last entry came.
#[test]
fn a_segment_read_in_parts_is_one() {
    let mut work = TimeLine::of(window());
    let first = entry(1, 1, false, &[(10, 5.0, WorkKind::Build, 0)]);
    assert!(work.take(TimelineJournal::Work, of_work(vec![first])));
    assert!(!segments(&work)[0].is_whole);
    let second = entry(2, 1, true, &[(20, 5.0, WorkKind::Layout, 0)]);
    assert!(work.take(TimelineJournal::Work, of_work(vec![second])));

    let sheet = segments(&work);
    assert_eq!(sheet.len(), 1);
    assert_eq!(sheet[0].bars.len(), 2);
    assert!(sheet[0].is_whole);
    assert_eq!(work.read_of(TimelineJournal::Work), Some(2));
    assert_eq!(sheet[0].span_us(), Some((10.0, 25.0)));
}

/// An answer with no entry leaves the place of the next read where it was.
#[test]
fn an_empty_answer_moves_no_cursor() {
    let mut work = TimeLine::of(window());
    let first = entry(7, 1, true, &[(10, 5.0, WorkKind::Build, 0)]);
    assert!(work.take(TimelineJournal::Work, of_work(vec![first])));
    assert!(!work.take(TimelineJournal::Work, of_work(Vec::new())));
    assert_eq!(work.read_of(TimelineJournal::Work), Some(7));
    assert_eq!(work.read_of(TimelineJournal::Frames), None);
}

/// A segment is joined to its frame by `submitted` and `settled`, and the engine's sets of
/// its epoch are laid on it.
#[test]
fn a_segments_frame_and_raster_are_joined_by_its_epoch() {
    let mut work = TimeLine::of(window());
    let events = [(10, 5.0, WorkKind::Build, 0)];
    let entries = vec![entry(1, 1, true, &events), entry(2, 2, true, &events)];
    assert!(work.take(TimelineJournal::Work, of_work(entries)));
    let mut submitted = fact(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(2);
    let mut settled = fact(2, FrameFactKind::Settled, 40);
    settled.frame = Some(9);
    let mut steps = fact(3, FrameFactKind::Steps, 40);
    steps.spans = vec![TimedSpan::new("encode", 30, 4)];
    let mut passes = fact(4, FrameFactKind::Passes, 40);
    passes.spans = vec![TimedSpan::new("main", 40, 2)];
    let facts = vec![submitted, settled, steps, passes];
    assert!(work.take(TimelineJournal::Frames, of_frames(facts)));

    let sheet = segments(&work);
    assert_eq!(sheet[0].epoch, None);
    assert_eq!(sheet[0].frame, None);
    let joined = &sheet[1];
    assert_eq!((joined.epoch, joined.frame), (Some(40), Some(9)));
    let lanes: Vec<_> = joined.steps.iter().map(|step| step.lane).collect();
    assert_eq!(lanes, [Lane::Raster, Lane::Gpu]);
    assert_eq!(joined.span_us(), Some((10.0, 42.0)));
}

/// The journals are read one after another, so a fact can be read before the events of its
/// segment: it waits for them.
#[test]
fn a_fact_read_before_its_segment_waits_for_it() {
    let mut work = TimeLine::of(window());
    let mut submitted = fact(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(1);
    let mut settled = fact(2, FrameFactKind::Settled, 40);
    settled.frame = Some(3);
    assert!(work.take(TimelineJournal::Frames, of_frames(vec![submitted, settled])));
    assert_eq!(segments(&work).len(), 0);

    let events = [(10, 5.0, WorkKind::Build, 0)];
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(1, 1, true, &events)])
    ));
    let sheet = segments(&work);
    assert_eq!((sheet[0].epoch, sheet[0].frame), (Some(40), Some(3)));
}

/// The oldest segments go once more events are kept than the app's own ring holds.
#[test]
fn the_oldest_segments_go_when_the_events_are_too_many() {
    let mut work = TimeLine::of(window());
    let events = vec![(10, 1.0, WorkKind::Layout, 0); 8192];
    let count = KEPT_EVENTS / events.len() + 2;
    for number in 1..=count as u64 {
        let read = of_work(vec![entry(number, number, true, &events)]);
        assert!(work.take(TimelineJournal::Work, read));
    }
    let sheet = segments(&work);
    assert_eq!(sheet.len(), KEPT_EVENTS / events.len());
    assert_eq!(sheet[0].number, 3);
}

/// A segment nothing more was learned of is the same allocation after a read, so a reader that
/// kept the earlier ones sees which changed.
#[test]
fn a_segment_nothing_was_learned_of_stays_the_same_one() {
    let mut work = TimeLine::of(window());
    let events = [(10, 5.0, WorkKind::Build, 0)];
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(1, 1, true, &events)])
    ));
    let before = segments(&work);
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(2, 2, true, &events)])
    ));
    let mut submitted = fact(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(2);
    assert!(work.take(TimelineJournal::Frames, of_frames(vec![submitted])));

    let after = segments(&work);
    assert!(Arc::ptr_eq(&before[0], &after[0]));
    assert_eq!(after[1].epoch, Some(40));
}

/// A fact of a segment that is kept no longer is dropped, and one of a segment to come waits.
#[test]
fn a_fact_of_a_segment_that_is_gone_does_not_wait() {
    let mut work = TimeLine::of(window());
    let events = [(10, 5.0, WorkKind::Build, 0)];
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(5, 5, true, &events)])
    ));
    let mut gone = fact(1, FrameFactKind::Submitted, 40);
    gone.segment = Some(2);
    let mut settled = fact(2, FrameFactKind::Settled, 40);
    settled.frame = Some(7);
    assert!(work.take(TimelineJournal::Frames, of_frames(vec![gone, settled])));
    // No app gives one epoch to two segments. This one does so that a fact that had waited for
    // the segment that is gone would show: it would land on the segment that is given its epoch.
    let mut submitted = fact(3, FrameFactKind::Submitted, 40);
    submitted.segment = Some(5);
    assert!(work.take(TimelineJournal::Frames, of_frames(vec![submitted])));
    // What waits is tried again when more work is read.
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(6, 6, true, &events)])
    ));

    let kept = segments(&work);
    assert_eq!((kept[0].epoch, kept[0].frame), (Some(40), None));
}

/// A frame whose tracks redraw at every tick gets a set of steps at each with no segment between
/// them, and its segment keeps a bounded number of them.
#[test]
fn a_segment_keeps_a_bounded_number_of_steps() {
    let mut work = TimeLine::of(window());
    let events = [(10, 5.0, WorkKind::Build, 0)];
    assert!(work.take(
        TimelineJournal::Work,
        of_work(vec![entry(1, 1, true, &events)])
    ));
    let mut submitted = fact(1, FrameFactKind::Submitted, 3);
    submitted.segment = Some(1);
    let mut facts = vec![submitted];
    for tick in 0..=(SEGMENT_STEPS as u64) {
        let mut steps = fact(tick + 2, FrameFactKind::Steps, 3);
        steps.spans = vec![TimedSpan::new("present", 100 + tick * 16_000, 400)];
        facts.push(steps);
    }
    assert!(work.take(TimelineJournal::Frames, of_frames(facts)));

    assert_eq!(segments(&work)[0].steps.len(), SEGMENT_STEPS);
}
