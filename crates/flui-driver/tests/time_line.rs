//! A client's time line: the journals of `perf.read` joined into segments (ADR-0603).

use flui_driver::protocol::act::JournalSpan;
use flui_driver::protocol::events::{Event, FrameEvent, FrameRaster, GapEvent, InputEvent};
use flui_driver::protocol::input::{DeviceClass, InputKind, JournalEntry};
use flui_driver::protocol::timeline::{
    FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry, WorkKind,
    WorkSubject,
};
use flui_driver::protocol::tree::WindowId;
use std::sync::Arc;

use flui_driver::time_line::{
    Bar, Breakdown, CallTree, KEPT_EVENTS, KEPT_INPUTS, Lane, SEGMENT_STEPS, Segment, Step,
    TimeLine,
};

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

fn bar(kind: WorkKind, depth: u8, began_us: u64, spent_us: f64, subject: u64) -> Bar {
    Bar {
        began_us,
        spent_us,
        kind,
        depth,
        subject,
    }
}

/// A frame of 1000: two builds of one view of 100 each, a layout of 500 that held a layout of 200,
/// which held a build of 50, then 60 of semantics and 40 of the scene.
fn worked() -> Segment {
    Segment {
        bars: vec![
            bar(WorkKind::Build, 0, 10, 100.0, 1),
            bar(WorkKind::Build, 0, 120, 100.0, 1),
            bar(WorkKind::Build, 2, 350, 50.0, 2),
            bar(WorkKind::Layout, 1, 320, 200.0, 3),
            bar(WorkKind::Layout, 0, 300, 500.0, 4),
            bar(WorkKind::Semantics, 0, 820, 60.0, 6),
            bar(WorkKind::Scene, 0, 890, 40.0, 7),
            bar(WorkKind::Phase, 0, 0, 1000.0, 5),
        ],
        ..Segment::default()
    }
}

/// The subjects of `segment` with how often, how long by themselves and how long in all.
fn shares(segment: &Segment) -> Vec<(u64, u32, f64, f64)> {
    let shares = segment.breakdown().shares.into_iter();
    shares
        .map(|share| (share.subject, share.times, share.own_us, share.spent_us))
        .collect()
}

#[test]
fn the_kinds_add_up_to_the_whole_segment() {
    let told = worked().breakdown();
    let kinds = [
        told.build_us,
        told.layout_us,
        told.paint_us,
        told.semantics_us,
        told.scene_us,
        told.rest_us,
    ];
    assert_eq!(kinds, [250.0, 450.0, 0.0, 60.0, 40.0, 200.0]);
    assert_eq!(kinds.iter().sum::<f64>(), 1000.0);
}

#[test]
fn a_share_is_told_with_and_without_what_it_held_the_heaviest_first() {
    let told = [
        (4, 1, 300.0, 500.0),
        (1, 2, 200.0, 200.0),
        (3, 1, 150.0, 200.0),
        (6, 1, 60.0, 60.0),
        (2, 1, 50.0, 50.0),
        (7, 1, 40.0, 40.0),
    ];
    assert_eq!(shares(&worked()), told);
}

/// The app writes a depth in a byte, so a tree deeper than that has parents and children at the
/// same one.
#[test]
fn below_the_deepest_step_what_began_within_a_bar_is_what_it_held() {
    let deep =
        |began_us, spent_us, subject| bar(WorkKind::Layout, u8::MAX, began_us, spent_us, subject);
    let segment = Segment {
        bars: vec![
            deep(100, 5.0, 1),
            deep(120, 10.0, 2),
            deep(110, 40.0, 3),
            bar(WorkKind::Layout, u8::MAX - 1, 90, 80.0, 4),
            bar(WorkKind::Phase, 0, 0, 200.0, 5),
        ],
        ..Segment::default()
    };
    let told = [
        (4, 1, 35.0, 80.0),
        (3, 1, 30.0, 40.0),
        (2, 1, 10.0, 10.0),
        (1, 1, 5.0, 5.0),
    ];
    assert_eq!(shares(&segment), told);
    assert_eq!(segment.breakdown().rest_us, 120.0);
}

/// A frame whose tracks redraw at a tick has a set of steps for each time, and the engine may have
/// told the passes of one alone.
#[test]
fn a_frame_that_is_drawn_again_is_told_as_it_was_drawn_first() {
    let mut work = TimeLine::of(window());
    let whole = entry(1, 1, true, &[(0, 1000.0, WorkKind::Phase, 0)]);
    work.take(TimelineJournal::Work, of_work(vec![whole]));
    let mut submitted = fact(1, FrameFactKind::Submitted, 7);
    submitted.segment = Some(1);
    let timed = |seq, kind, spans: &[(&str, u64, u64)]| {
        let mut timed = fact(seq, kind, 7);
        let spans = spans.iter();
        timed.spans = spans
            .map(|&(name, began, spent)| TimedSpan::new(name, began, spent))
            .collect();
        timed
    };
    let (steps, passes) = (FrameFactKind::Steps, FrameFactKind::Passes);
    let facts = vec![
        submitted,
        timed(2, steps, &[("draw", 1000, 300), ("present", 1350, 100)]),
        timed(3, passes, &[("runs", 1300, 50), ("runs", 1350, 20)]),
        timed(4, passes, &[("runs", 17_000, 900)]),
        timed(5, steps, &[("draw", 33_000, 7000)]),
    ];
    work.take(TimelineJournal::Frames, of_frames(facts));

    let segment = &segments(&work)[0];
    assert_eq!(segment.steps.len(), 6, "all are kept");
    let told = segment.breakdown();
    assert_eq!((told.raster_us, told.gpu_us), (400.0, 70.0));
}

/// Render objects are told by their type, so a row in a row is a subject within itself.
#[test]
fn a_subject_within_itself_took_no_longer_than_its_outermost() {
    let segment = Segment {
        bars: vec![
            bar(WorkKind::Paint, 2, 130, 20.0, 1),
            bar(WorkKind::Layout, 2, 120, 300.0, 1),
            bar(WorkKind::Layout, 1, 110, 400.0, 1),
            bar(WorkKind::Layout, 0, 100, 500.0, 1),
            bar(WorkKind::Layout, 0, 700, 50.0, 1),
            bar(WorkKind::Phase, 0, 0, 1000.0, 2),
        ],
        ..Segment::default()
    };
    // The paint is work of another kind, and has a share of its own.
    let told = [(1, 4, 530.0, 550.0), (1, 1, 20.0, 20.0)];
    assert_eq!(shares(&segment), told);
}

/// The kinds and the shares of two frames together are the sums of each one's.
#[test]
fn a_breakdown_of_several_segments_adds_them_up() {
    let frame = worked();
    let told = Breakdown::of([&frame, &frame]);
    let kinds = [
        told.build_us,
        told.layout_us,
        told.semantics_us,
        told.scene_us,
        told.rest_us,
    ];
    assert_eq!(kinds, [500.0, 900.0, 120.0, 80.0, 400.0]);
    let heaviest = &told.shares[0];
    assert_eq!((heaviest.subject, heaviest.times), (4, 2));
    assert_eq!((heaviest.own_us, heaviest.spent_us), (600.0, 1000.0));
}

/// A tree as lines, each node under what holds it, with how often and how long.
fn lines(tree: &CallTree) -> Vec<String> {
    let mut left: Vec<(usize, usize)> = tree.roots().iter().rev().map(|&at| (at, 0)).collect();
    let mut lines = Vec::new();
    while let Some((at, depth)) = left.pop() {
        let node = &tree.nodes()[at];
        lines.push(format!(
            "{}{} {}: {} x, {} own, {} in all",
            "  ".repeat(depth),
            node.kind.name(),
            node.subject,
            node.times,
            node.own_us,
            node.spent_us,
        ));
        left.extend(node.held.iter().rev().map(|&held| (held, depth + 1)));
    }
    lines
}

/// The same work in the same place of two frames is one node, and in another place another.
///
/// Red-check: let every bar stand at the root.
/// ```diff
/// src/time_line/call_tree.rs
/// -                let holder = place.holder.and_then(|holder| node_of[holder]);
/// +                let holder: Option<usize> = None;
/// ```
#[test]
fn a_call_tree_tells_what_held_what_over_all_its_segments() {
    let frame = worked();
    let other = Segment {
        bars: vec![
            // The view that the layout held, built by itself here.
            bar(WorkKind::Build, 0, 10, 900.0, 2),
            bar(WorkKind::Phase, 0, 0, 1000.0, 5),
        ],
        ..Segment::default()
    };
    let told = [
        "layout 4: 2 x, 600 own, 1000 in all",
        "  layout 3: 2 x, 300 own, 400 in all",
        "    build 2: 2 x, 100 own, 100 in all",
        "build 2: 1 x, 900 own, 900 in all",
        "build 1: 4 x, 400 own, 400 in all",
        "semantics 6: 2 x, 120 own, 120 in all",
        "scene 7: 2 x, 80 own, 80 in all",
    ];
    assert_eq!(lines(&CallTree::of([&frame, &frame, &other])), told);
}

/// Work told before the frame that holds it has ended stands at the root, and is not lost.
#[test]
fn a_segment_without_its_end_has_a_call_tree() {
    let mut frame = worked();
    frame.bars.pop();
    assert_eq!(CallTree::of([&frame]), CallTree::of([&worked()]));
    assert_eq!(CallTree::of([]), CallTree::default());
}

/// A share and a node lead to the bar that took the longest of theirs, whichever segment it is in.
#[test]
fn a_share_and_a_node_name_their_longest_bar() {
    let mut frames = [worked(), worked()];
    (frames[0].number, frames[1].number) = (8, 9);
    frames[1].bars[1].spent_us = 101.0;
    let told = Breakdown::of(&frames);
    let share = told.shares.iter().find(|share| share.subject == 1);
    let tree = CallTree::of(&frames);
    let node = tree.nodes().iter().find(|node| node.subject == 1);
    for longest in [share.map(|it| it.longest), node.map(|it| it.longest)] {
        let longest = longest.expect("the view was built");
        assert_eq!(
            (longest.segment, longest.bar, longest.spent_us),
            (9, 1, 101.0)
        );
    }
}

/// Bars that began in one microsecond stand in the order they were done, each before what it held:
/// the times of the app's clock tell neither.
///
/// Red-check: put what a bar held after the ones beside it.
/// ```diff
/// src/time_line/breakdown.rs
/// -            left.extend(beside[at]);
///              left.extend(first_held[at]);
/// +            left.extend(beside[at]);
/// ```
#[test]
fn bars_in_order_stand_each_before_what_it_held() {
    let frame = Segment {
        bars: vec![
            bar(WorkKind::Layout, 1, 10, 0.2, 3),
            bar(WorkKind::Layout, 0, 10, 0.4, 2),
            bar(WorkKind::Layout, 1, 10, 0.1, 5),
            bar(WorkKind::Layout, 0, 10, 0.4, 4),
            bar(WorkKind::Phase, 0, 10, 1.0, 1),
        ],
        ..Segment::default()
    };
    let told: Vec<u64> = (frame.in_order().iter())
        .map(|placed| frame.bars[placed.bar].subject)
        .collect();
    assert_eq!(told, [1, 2, 3, 4, 5]);
    let own: f64 = frame.in_order().iter().map(|placed| placed.own_us).sum();
    assert!((own - 1.0).abs() < 1e-9, "{own}");
}

/// The event of frame `number`, after which the GPU held `gpu` bytes.
fn frame_event(number: u64, gpu: u64) -> Event {
    let mut told = FrameEvent::new(window(), number, true);
    let mut raster = FrameRaster::new(100, 0);
    raster.gpu_memory_bytes = Some(gpu);
    told.raster = Some(raster);
    Event::WindowFrame(Box::new(told))
}

/// The app tells a frame as it is counted, which is before a client reads the journals as often as
/// after: the segment says the same either way.
#[test]
fn a_frames_event_is_joined_whenever_it_comes() {
    let read = |work: &mut TimeLine| {
        let entries = vec![entry(1, 1, true, &[(10, 5.0, WorkKind::Build, 0)])];
        work.take(TimelineJournal::Work, of_work(entries));
        let mut submitted = fact(1, FrameFactKind::Submitted, 40);
        submitted.segment = Some(1);
        let mut settled = fact(2, FrameFactKind::Settled, 40);
        settled.frame = Some(9);
        work.take(TimelineJournal::Frames, of_frames(vec![submitted, settled]));
    };
    let told = frame_event(9, 4096);
    let mut early = TimeLine::of(window());
    assert!(early.tell(&frame_event(8, 1024)), "of no segment");
    assert!(early.tell(&told));
    read(&mut early);
    let mut late = TimeLine::of(window());
    read(&mut late);
    assert!(late.tell(&told));

    for work in [early, late] {
        let segment = &segments(&work)[0];
        assert_eq!(segment.gpu_memory_bytes, Some(4096));
    }
}

/// Inputs stand on the axis of the work, which begins as the app made the time line: 500 on the
/// clock the app tells them by.
#[test]
fn inputs_are_told_on_the_axis_of_the_work() {
    let input = |window, seq, time_us| {
        let entry = JournalEntry::new(seq, DeviceClass::Mouse, InputKind::PointerDown, time_us);
        Event::InputEntryAdded(InputEvent::new(window, entry))
    };
    let mut work = TimeLine::of(window());
    let other = WindowId::nth(2).expect("a window");
    assert!(!work.tell(&input(other, 1, 900)), "of another window");
    assert!(work.tell(&input(window(), 1, 499)));
    assert!(work.tell(&input(window(), 2, 750)));
    assert_eq!(work.inputs().count(), 0, "the axis is not known yet");

    work.take(TimelineJournal::Work, of_work(Vec::new()));
    let told: Vec<_> = work
        .inputs()
        .map(|input| (input.seq, input.began_us))
        .collect();
    assert_eq!(told, [(2, 250)], "one before the time line is not on it");

    for seq in 3..=KEPT_INPUTS as u64 + 3 {
        work.tell(&input(window(), seq, 1000));
    }
    assert_eq!(work.inputs().count(), KEPT_INPUTS);
    assert_eq!(work.inputs().next().map(|input| input.seq), Some(4));
}

/// The app says which inputs a frame followed. The first frame that presented after one is told of
/// it, whatever the times of the two are, and a later frame does not take it over.
///
/// Red-check:
/// ```diff
/// src/time_line/input.rs
/// -                    return self.lose(told.frame);
/// +                    return false;
/// ```
#[test]
fn an_input_is_told_with_the_first_frame_that_presented_after_it() {
    let mut work = TimeLine::of(window());
    for seq in 1..=4 {
        let entry = JournalEntry::new(seq, DeviceClass::Mouse, InputKind::Scroll, 500 + seq);
        work.tell(&Event::InputEntryAdded(InputEvent::new(window(), entry)));
    }
    let mut frame = |number, presented, from, to| {
        let mut told = FrameEvent::new(window(), number, presented);
        told.inputs = Some(JournalSpan { from, to });
        work.tell(&Event::WindowFrame(Box::new(told)))
    };
    assert!(!frame(6, false, 1, 1), "one that was skipped shows nothing");
    assert!(frame(7, true, 1, 2));
    assert!(frame(8, true, 2, 3));
    assert!(!frame(9, true, 1, 3), "each was told of already");
    // The GPU lost the last one: the next that presents is told with its inputs.
    assert!(frame(8, false, 0, 0));
    assert!(frame(10, true, 3, 3));

    assert!(work.tell(&Event::EventsGap(GapEvent::new(5))));
    assert_eq!(work.untold(), 5);
    work.take(TimelineJournal::Work, of_work(Vec::new()));
    let told: Vec<_> = work.inputs().map(|input| input.frame).collect();
    assert_eq!(told, [Some(7), Some(7), Some(10), None]);
}

/// What an input led to goes with the oldest segments, and the input with it.
#[test]
fn the_inputs_before_the_oldest_segments_go_with_them() {
    let mut work = TimeLine::of(window());
    for seq in 1..=4 {
        let entry = JournalEntry::new(seq, DeviceClass::Mouse, InputKind::Scroll, 500 + seq * 100);
        work.tell(&Event::InputEntryAdded(InputEvent::new(window(), entry)));
    }
    // Segments at 150, 250, 350 of which only the last two are kept.
    let events = KEPT_EVENTS / 2;
    for number in 1..=3 {
        let events = vec![(number * 100 + 50, 1.0, WorkKind::Layout, 0); events];
        work.take(
            TimelineJournal::Work,
            of_work(vec![entry(number, number, true, &events)]),
        );
    }
    assert_eq!(segments(&work)[0].number, 2);
    let told: Vec<_> = work.inputs().map(|input| input.began_us).collect();
    assert_eq!(told, [200, 300, 400], "the one at 100 led to nothing kept");
}

/// An input whose frame is still on the time line stays with it, whatever turned between the two.
#[test]
fn an_input_stays_while_its_frame_does() {
    let mut work = TimeLine::of(window());
    let input = JournalEntry::new(1, DeviceClass::Mouse, InputKind::Scroll, 600);
    work.tell(&Event::InputEntryAdded(InputEvent::new(window(), input)));
    let mut told = FrameEvent::new(window(), 9, true);
    told.inputs = Some(JournalSpan { from: 1, to: 1 });
    work.tell(&Event::WindowFrame(Box::new(told)));

    // The second has the frame, and the third takes the room of the first.
    let half = |began| vec![(began, 1.0, WorkKind::Layout, 0); KEPT_EVENTS / 2];
    let read = of_work(vec![
        entry(1, 1, true, &half(150)),
        entry(2, 2, true, &[(250, 1.0, WorkKind::Paint, 0)]),
    ]);
    work.take(TimelineJournal::Work, read);
    let mut submitted = fact(1, FrameFactKind::Submitted, 40);
    submitted.segment = Some(2);
    let mut settled = fact(2, FrameFactKind::Settled, 40);
    settled.frame = Some(9);
    work.take(TimelineJournal::Frames, of_frames(vec![submitted, settled]));
    let read = of_work(vec![entry(3, 3, true, &half(350))]);
    work.take(TimelineJournal::Work, read);

    assert_eq!(segments(&work)[0].number, 2);
    assert_eq!(work.inputs().count(), 1);
}

/// The steps and the passes are added up by their names over all the segments, a redraw at a tick
/// aside, and each says where its longest is.
#[test]
fn the_engines_steps_are_added_up_by_their_names() {
    let step = |lane, set, name: &str, spent_us| Step {
        lane,
        set,
        name: name.into(),
        began_us: 0,
        spent_us,
    };
    let of = |number, steps| Segment {
        number,
        steps,
        ..Segment::default()
    };
    let first = of(
        1,
        vec![
            step(Lane::Raster, 0, "main", 5),
            step(Lane::Gpu, 0, "blur", 40),
            step(Lane::Gpu, 0, "main", 10),
        ],
    );
    let second = of(
        2,
        vec![
            step(Lane::Gpu, 0, "main", 60),
            step(Lane::Gpu, 1, "main", 900),
        ],
    );
    let told = Breakdown::of([&first, &second]);
    let steps: Vec<_> = (told.steps.iter())
        .map(|step| {
            let longest = (step.longest.segment, step.longest.step);
            (step.lane, &*step.name, step.times, step.spent_us, longest)
        })
        .collect();
    assert_eq!(
        steps,
        [
            (Lane::Gpu, "main", 2, 70.0, (2, 0)),
            (Lane::Gpu, "blur", 1, 40.0, (1, 1)),
            (Lane::Raster, "main", 1, 5.0, (1, 0)),
        ]
    );
    assert_eq!((told.raster_us, told.gpu_us), (5.0, 110.0));
}

/// What an app says its work is about takes a bounded room here, however long the names are.
#[test]
fn the_subjects_that_are_kept_are_bounded() {
    let mut work = TimeLine::of(window());
    let mut answer = |numbers: std::ops::RangeInclusive<u64>| {
        let mut told = Timeline::new(500);
        let name = "n".repeat(64 * 1024);
        told.subjects = numbers
            .map(|seq| WorkSubject::new(seq, name.clone(), None))
            .collect();
        work.take(TimelineJournal::Subjects, told)
    };
    assert!(answer(1..=100));
    assert!(answer(101..=200));
    let kept: usize = work
        .subjects()
        .iter()
        .map(|subject| subject.name.len())
        .sum();
    assert!(
        kept > 6 << 20 && kept <= 8 << 20,
        "{kept} bytes of names are kept"
    );
    assert!(work.subject(1).is_some() && work.subject(200).is_none());
    assert_eq!(work.read_of(TimelineJournal::Subjects), Some(200));
}

/// A redraw is no first drawing of a frame whose own set came without its steps.
#[test]
fn a_redraw_after_an_emptied_set_is_a_redraw() {
    let mut work = TimeLine::of(window());
    let first = entry(1, 1, true, &[(10, 5.0, WorkKind::Phase, 0)]);
    work.take(TimelineJournal::Work, of_work(vec![first]));
    let mut submitted = fact(1, FrameFactKind::Submitted, 3);
    submitted.segment = Some(1);
    let emptied = fact(2, FrameFactKind::Steps, 3);
    let mut redraw = fact(3, FrameFactKind::Steps, 3);
    redraw.spans = vec![TimedSpan::new("encode", 5000, 100)];
    work.take(
        TimelineJournal::Frames,
        of_frames(vec![submitted, emptied, redraw]),
    );
    let sheet = segments(&work);
    assert_eq!(sheet[0].steps[0].set, 1);
    assert_eq!(sheet[0].breakdown().raster_us, 0.0);
}

/// More facts than wait for their segments are lost, and the segments they were about say that they may
/// have been handed over.
#[test]
fn a_segment_whose_fact_waited_too_long_may_have_been_submitted() {
    let mut work = TimeLine::of(window());
    let submits = (1..=4100).map(|number| {
        let mut submitted = fact(number, FrameFactKind::Submitted, number);
        submitted.segment = Some(number);
        submitted
    });
    work.take(TimelineJournal::Frames, of_frames(submits.collect()));
    assert_eq!(work.dropped(), 4);
    let entries = (1..=4100).map(|number| {
        entry(
            number,
            number,
            true,
            &[(number * 10, 5.0, WorkKind::Phase, 0)],
        )
    });
    work.take(TimelineJournal::Work, of_work(entries.collect()));
    for segment in work.segments() {
        let is_lost = segment.number <= 4;
        assert_eq!(segment.epoch.is_none(), is_lost, "{segment:?}");
        assert_eq!(segment.may_have_been_submitted, is_lost, "{segment:?}");
    }
}

/// Facts that wait take a bounded room, whatever an app names its steps.
#[test]
fn the_facts_that_wait_are_bounded_by_what_they_take() {
    let mut work = TimeLine::of(window());
    let mib = "n".repeat(1 << 20);
    for seq in 1..=20 {
        let mut steps = fact(seq, FrameFactKind::Steps, 7);
        steps.spans = vec![TimedSpan::new(mib.clone(), 10, 5)];
        work.take(TimelineJournal::Frames, of_frames(vec![steps]));
    }
    assert_eq!(
        work.dropped(),
        13,
        "seven of 1 MiB fit in 8 with their rest"
    );
}

/// The names of the steps that are kept take a bounded room: one that comes past it is said to be
/// unnamed, and one that is known costs nothing more.
#[test]
fn the_names_of_steps_are_bounded() {
    let mut work = TimeLine::of(window());
    let first = entry(1, 1, true, &[(10, 5.0, WorkKind::Phase, 0)]);
    work.take(TimelineJournal::Work, of_work(vec![first]));
    let mut submitted = fact(1, FrameFactKind::Submitted, 3);
    submitted.segment = Some(1);
    work.take(TimelineJournal::Frames, of_frames(vec![submitted]));
    let names = (0..20).map(|nth| format!("{nth:02}{}", "n".repeat(1 << 20)));
    let names: Vec<String> = names.collect();
    for (seq, name) in (2..).zip(names.iter().chain(&names)) {
        let mut steps = fact(seq, FrameFactKind::Steps, 3);
        steps.spans = vec![TimedSpan::new(name.clone(), 10, 5)];
        work.take(TimelineJournal::Frames, of_frames(vec![steps]));
    }
    let sheet = segments(&work);
    let steps = &sheet[0].steps;
    assert_eq!(steps.len(), 40);
    let kept: Vec<bool> = steps.iter().map(|step| step.name.len() > 1 << 20).collect();
    let expected: Vec<bool> = (0..40).map(|at| at % 20 < 7).collect();
    assert_eq!(kept, expected);
    assert_eq!(&*steps[39].name, "a step whose name was not kept");
    assert!(Arc::ptr_eq(&steps[0].name, &steps[20].name));
}
