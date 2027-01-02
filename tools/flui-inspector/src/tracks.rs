//! The rows over the owners' work on the chart of a time line: the inputs with the pictures that
//! answered them, the engine's steps, and the memory the app held.

use std::sync::Arc;

use flui_driver::protocol::input::InputKind;
use flui_driver::time_line::{Bar, Input, Lane, Segment};
use rustc_hash::FxHashMap;

use crate::work::VisiblePart;

/// One of the rows that stay over those of the owners' work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Track {
    /// Each input, for as long as it waited for its picture.
    Input,
    /// The steps of the raster, or the passes of the GPU.
    Engine(Lane),
    Memory(Memory),
}

/// What memory was counted after a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Memory {
    /// The Rust heap.
    Heap,
    /// What the GPU held after the segment's frame.
    Gpu,
}

impl Track {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Engine(Lane::Gpu) => "GPU",
            Self::Engine(_) => "Raster",
            Self::Memory(Memory::Heap) => "Heap",
            Self::Memory(Memory::Gpu) => "GPU memory",
        }
    }
}

/// The longest the owners may have done nothing between an input and the segment of its frame for
/// the whole of it to be drawn as a wait, in microseconds. The first frame after an input that
/// changed nothing may come minutes later, and of something else; a handler that ran for as long is
/// told the same way, and five seconds is when a window that answers nothing is taken for hung.
const IDLE: f64 = 5_000_000.0;

/// What came after an input.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Answer {
    /// No frame, as far as the app told.
    Nothing,
    /// The frame of this number, whose segment is not on the time line: it is not read yet, or was
    /// let go.
    Frame(u64),
    /// A frame whose segment is known.
    Drawn {
        /// The number of that segment.
        segment: u64,
        /// When the frame was drawn, as far as the engine has told.
        ended_us: f64,
        /// How much of the time until that segment began the owners did nothing: the frame was
        /// waited for, or the app's own code ran, which no segment holds.
        idle_us: f64,
    },
}

/// One input, and what answered it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct AnsweredInput {
    pub(crate) input: Input,
    pub(crate) answer: Answer,
}

impl AnsweredInput {
    /// When it came.
    pub(crate) const fn began_us(&self) -> f64 {
        self.input.began_us as f64
    }

    /// How long after it the first picture was drawn; zero where that is not known.
    pub(crate) fn waited_us(&self) -> f64 {
        match self.answer {
            Answer::Drawn { ended_us, .. } => (ended_us - self.began_us()).max(0.0),
            Answer::Nothing | Answer::Frame(_) => 0.0,
        }
    }

    /// How long it is drawn. A point is all there is of one that no work came after for longer than
    /// [`IDLE`], and of a pointer that only moves, which tells one place after another.
    pub(crate) fn drawn_us(&self) -> f64 {
        match self.answer {
            Answer::Drawn { idle_us, .. }
                if idle_us <= IDLE && self.input.kind != InputKind::PointerMove =>
            {
                self.waited_us()
            }
            _ => 0.0,
        }
    }
}

/// How much was held from one moment on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Level {
    pub(crate) from_us: f64,
    pub(crate) bytes: u64,
    /// The segment it was counted after.
    pub(crate) segment: u64,
}

/// What the rows over the owners' work are drawn from.
#[derive(Debug, Clone, Default)]
pub(crate) struct Tracks {
    /// In the order the app was given them.
    inputs: Arc<[AnsweredInput]>,
    heap: Arc<[Level]>,
    gpu_memory: Arc<[Level]>,
}

impl PartialEq for Tracks {
    fn eq(&self, other: &Self) -> bool {
        // A pane is built again as a pointer moves over it, with the same thousands of these.
        fn is_same<T: PartialEq>(one: &Arc<[T]>, other: &Arc<[T]>) -> bool {
            Arc::ptr_eq(one, other) || one == other
        }
        is_same(&self.inputs, &other.inputs)
            && is_same(&self.heap, &other.heap)
            && is_same(&self.gpu_memory, &other.gpu_memory)
    }
}

/// When the owners were at work.
struct Work {
    /// For each segment, when its work began and the latest end of it and of all before it; where
    /// it has none, what was so before it. Both rise along the segments.
    spans: Vec<(f64, f64)>,
    /// For each segment, how long the owners did nothing since the first of them began.
    idle: Vec<f64>,
}

impl Work {
    fn of(segments: &[Arc<Segment>]) -> Self {
        let (mut spans, mut idle) = (Vec::new(), Vec::new());
        let mut last: Option<(f64, f64)> = None;
        let mut rested = 0.0;
        for segment in segments {
            let bars = segment.bars.iter();
            let worked = bars.map(|bar| (bar.began_us as f64, bar.ended_us()));
            let worked = worked.reduce(|one, other| (one.0.min(other.0), one.1.max(other.1)));
            if let Some((began, ended)) = worked {
                let (from, until) = last.unwrap_or((began, began));
                rested += (began - until).max(0.0);
                last = Some((began.max(from), ended.max(until)));
            }
            spans.push(last.unwrap_or((f64::NEG_INFINITY, f64::NEG_INFINITY)));
            idle.push(rested);
        }
        Self { spans, idle }
    }

    /// How long the owners did nothing between `us` and the start of the segment at `place`.
    fn idle_between(&self, us: f64, place: usize) -> f64 {
        let next = self.spans.partition_point(|&(began, _)| began < us);
        if next > place {
            return 0.0;
        }
        let before = next.checked_sub(1).map_or(us, |last| self.spans[last].1);
        let first = (self.spans[next].0 - before.max(us)).max(0.0);
        first + self.idle[place] - self.idle[next]
    }
}

impl Tracks {
    /// The `inputs` and the memory of `segments`.
    pub(crate) fn of(inputs: impl Iterator<Item = Input>, segments: &[Arc<Segment>]) -> Self {
        let work = Work::of(segments);
        let levels = |held: fn(&Segment) -> Option<u64>| {
            let ended = work.spans.iter().map(|&(_, ended)| ended);
            let levels = segments.iter().zip(ended).filter_map(|(segment, ended)| {
                Some(Level {
                    from_us: Some(ended).filter(|ended| ended.is_finite())?,
                    bytes: held(segment)?,
                    segment: segment.number,
                })
            });
            levels.collect()
        };
        let frames = segments.iter().enumerate();
        let mut frames: FxHashMap<u64, FrameDrawTime> = frames
            .filter_map(|(place, segment)| Some((segment.frame?, FrameDrawTime::At(place))))
            .collect();
        let answered = inputs.map(|input| {
            let answer = match input.frame {
                None => Answer::Nothing,
                Some(frame) => match frames.get_mut(&frame) {
                    None => Answer::Frame(frame),
                    Some(drawn) => {
                        let (place, ended_us) = drawn.told(segments);
                        Answer::Drawn {
                            segment: segments[place].number,
                            ended_us,
                            idle_us: work.idle_between(input.began_us as f64, place),
                        }
                    }
                },
            };
            AnsweredInput { input, answer }
        });
        Self {
            inputs: answered.collect(),
            heap: levels(|segment| segment.heap_bytes),
            gpu_memory: levels(|segment| segment.gpu_memory_bytes),
        }
    }

    /// The rows from the top: those of memory only where the app counted any.
    pub(crate) fn rows(&self) -> impl Iterator<Item = Track> + '_ {
        let always = [
            Track::Input,
            Track::Engine(Lane::Raster),
            Track::Engine(Lane::Gpu),
        ];
        let counted = [Memory::Heap, Memory::Gpu]
            .into_iter()
            .filter(|&memory| !self.levels(memory).is_empty());
        always.into_iter().chain(counted.map(Track::Memory))
    }

    pub(crate) fn inputs(&self) -> &[AnsweredInput] {
        &self.inputs
    }

    /// From when the first of the inputs came to when the last did; they are in the order the app
    /// was given them, which may be another.
    pub(crate) fn inputs_from_to(&self) -> Option<(f64, f64)> {
        let began = self.inputs.iter().map(AnsweredInput::began_us);
        Some((began.clone().reduce(f64::min)?, began.reduce(f64::max)?))
    }

    /// The input numbered `seq`.
    pub(crate) fn input(&self, seq: u64) -> Option<&AnsweredInput> {
        let numbered = |answered_input: &AnsweredInput| answered_input.input.seq;
        let at = self.inputs.binary_search_by_key(&seq, numbered).ok()?;
        self.inputs.get(at)
    }

    /// The inputs that a chart `width` wide that shows `visible_part` draws, each with its left and
    /// its right edge, and those over the others last: the places a pointer went by are under what
    /// a person waits on.
    pub(crate) fn inputs_drawn(
        &self,
        visible_part: &VisiblePart,
        width: f64,
    ) -> Vec<(&AnsweredInput, f64, f64)> {
        let mut drawn = Vec::new();
        for is_move in [true, false] {
            let inputs = self.inputs.iter();
            let inputs = inputs.filter(|one| (one.input.kind == InputKind::PointerMove) == is_move);
            let bars = inputs.map(|one| (one, one.began_us(), one.began_us() + one.drawn_us()));
            drawn.extend(bars_drawn(bars, visible_part, width));
        }
        drawn
    }

    /// What was held of `memory`, from the first moment on.
    pub(crate) fn levels(&self, memory: Memory) -> &[Level] {
        match memory {
            Memory::Heap => &self.heap,
            Memory::Gpu => &self.gpu_memory,
        }
    }

    /// The place among the levels of `memory` of the one that was counted after `segment`.
    pub(crate) fn level_after(&self, memory: Memory, segment: u64) -> Option<usize> {
        let numbered = |level: &Level| level.segment;
        self.levels(memory)
            .binary_search_by_key(&segment, numbered)
            .ok()
    }

    /// The stretches that a chart `width` wide that shows `visible_part` draws of `memory`, which
    /// was told `until_us`: the left and the right edge of each, and the level between them, the
    /// most of those that were each held for less than a pixel, so that none is missed.
    pub(crate) fn levels_drawn(
        &self,
        memory: Memory,
        visible_part: &VisiblePart,
        width: f64,
        until_us: f64,
    ) -> Vec<(f64, f64, Level)> {
        let levels = self.levels(memory);
        let first = levels.partition_point(|level| level.from_us <= visible_part.us_at(0.0));
        let first = first.saturating_sub(1);
        let mut drawn = Vec::new();
        // Where the levels that are too short for a pixel of their own began, and the most of them.
        let mut short: Option<(f64, Level)> = None;
        for (place, &level) in levels.iter().enumerate().skip(first) {
            let mut left = visible_part.x_of(level.from_us).max(0.0);
            if left > width {
                break;
            }
            let next = levels.get(place + 1).map(|next| next.from_us);
            let right = visible_part.x_of(next.unwrap_or(until_us)).min(width);
            if right - left < 1.0 {
                let (from, most) = short.unwrap_or((left, level));
                let most = if most.bytes < level.bytes {
                    level
                } else {
                    most
                };
                short = Some((from, most));
            }
            if let Some((from, most)) = short.filter(|(from, _)| right - from >= 1.0) {
                // One that is wide enough follows in what is left of its place.
                let to = if right - left < 1.0 {
                    right
                } else {
                    left.max(from + 1.0)
                };
                drawn.push((from, to, most));
                (short, left) = (None, to);
            }
            if right - left >= 1.0 {
                drawn.push((left, right, level));
            } else if right > left && short.is_none() {
                // What the pixel of the short ones left of it.
                short = Some((left, level));
            }
        }
        drawn.extend(short.map(|(from, most)| (from, from + 1.0, most)));
        drawn
    }
}

/// When a frame was drawn: read off its segment once, for all the inputs that it answers.
#[derive(Clone, Copy)]
enum FrameDrawTime {
    /// It is the one of the segment at this place.
    At(usize),
    Told(usize, f64),
}

impl FrameDrawTime {
    /// The place of its segment, and when it was drawn as far as is known.
    fn told(&mut self, segments: &[Arc<Segment>]) -> (usize, f64) {
        match *self {
            Self::Told(place, ended_us) => (place, ended_us),
            Self::At(place) => {
                let segment = &segments[place];
                let steps = segment.first_steps();
                let drawn = steps.map(|step| (step.began_us + step.spent_us) as f64);
                let worked = segment.bars.iter().map(Bar::ended_us);
                let ended_us = drawn.chain(worked).fold(0.0, f64::max);
                *self = Self::Told(place, ended_us);
                (place, ended_us)
            }
        }
    }
}

/// Those of `bars`, each from one time to another, that are drawn on a chart `width` wide that
/// shows `visible_part`, with their left and their right edge: a pixel wide at the least. One that
/// begins in the pixel the one before it began in and goes on no longer adds nothing a person could
/// see.
pub(crate) fn bars_drawn<T>(
    bars: impl Iterator<Item = (T, f64, f64)>,
    visible_part: &VisiblePart,
    width: f64,
) -> impl Iterator<Item = (T, f64, f64)> {
    let mut last = (f64::NEG_INFINITY, f64::NEG_INFINITY);
    bars.filter_map(move |(bar, from, to)| {
        let left = visible_part.x_of(from);
        let right = visible_part.x_of(to).max(left + 1.0);
        let is_seen = left >= last.0 + 0.5 || right > last.1 + 0.5;
        if right < 0.0 || left > width || !is_seen {
            return None;
        }
        last = (left, right);
        Some((bar, left, right))
    })
}

#[cfg(test)]
mod tests {
    use flui_driver::protocol::act::JournalSpan;
    use flui_driver::protocol::events::{Event, FrameEvent, FrameRaster, InputEvent};
    use flui_driver::protocol::input::{DeviceClass, JournalEntry};
    use flui_driver::protocol::timeline::{
        FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry, WorkKind,
    };
    use flui_driver::time_line::TimeLine;

    use crate::work::tests::take;
    use crate::work::{AXIS, Mark, MarkTarget, ROW, Sheet};

    use super::*;

    /// A time line of the segments `worked`, each from when and for how long, whose frame has the
    /// number of the segment and seven more; the first has none.
    fn read_of(worked: &[(u64, f64)]) -> TimeLine {
        let mut read = TimeLine::of(take().stage.window);
        let mut work = Timeline::new(0);
        let mut frames = Timeline::new(0);
        for (number, &(began, spent)) in (1..).zip(worked) {
            let mut entry = WorkEntry::new(number, number, true);
            entry.push(began, spent, WorkKind::Phase, 0, 1);
            entry.heap_bytes = Some([4096, 6144, 5120][number as usize % 3]);
            work.work.push(entry);
            if number > 1 {
                let mut submitted = FrameFact::new(2 * number, FrameFactKind::Submitted, number);
                submitted.segment = Some(number);
                let mut settled = FrameFact::new(2 * number + 1, FrameFactKind::Settled, number);
                settled.frame = Some(number + 7);
                frames.frames.extend([submitted, settled]);
            }
        }
        assert!(read.take(TimelineJournal::Work, work));
        assert!(read.take(TimelineJournal::Frames, frames));
        read
    }

    fn input(read: &mut TimeLine, seq: u64, kind: InputKind, time_us: u64) {
        let entry = JournalEntry::new(seq, DeviceClass::Mouse, kind, time_us);
        let window = take().stage.window;
        assert!(read.tell(&Event::InputEntryAdded(InputEvent::new(window, entry))));
    }

    /// Tells `read` of `frame`, which followed the inputs `from` to `to`.
    fn frame(read: &mut TimeLine, frame: u64, from: u64, to: u64, gpu_bytes: Option<u64>) {
        let mut told = FrameEvent::new(take().stage.window, frame, true);
        told.inputs = Some(JournalSpan { from, to });
        let mut raster = FrameRaster::new(400, 0);
        raster.gpu_memory_bytes = gpu_bytes;
        told.raster = Some(raster);
        assert!(read.tell(&Event::WindowFrame(Box::new(told))));
    }

    /// Segments at 1000, 40 000 and 400 000 of 500 µs each, with 6, 5 and 4 KiB of heap after them.
    /// The first only turned; the second handed over frame 9, which the raster drew until 41 000,
    /// and the third frame 10. The GPU held 3 MiB after frame 9.
    ///
    /// Frame 9 followed a wheel at 600, a pointer that went down at 900 and moved at 950. Frame 11,
    /// which is not on the time line, followed a key at 450 000, and nothing a later one.
    fn sheet() -> Sheet {
        let mut read = read_of(&[(1000, 500.0), (40_000, 500.0), (400_000, 500.0)]);
        let mut steps = FrameFact::new(9, FrameFactKind::Steps, 2);
        steps.spans = vec![TimedSpan::new("draw", 40_600, 400)];
        let mut frames = Timeline::new(0);
        frames.frames.push(steps);
        assert!(read.take(TimelineJournal::Frames, frames));
        let inputs = [
            (InputKind::Scroll, 600),
            (InputKind::PointerDown, 900),
            (InputKind::PointerMove, 950),
            (InputKind::KeyDown, 450_000),
            (InputKind::KeyUp, 460_000),
        ];
        for (seq, (kind, time_us)) in (1..).zip(inputs) {
            input(&mut read, seq, kind, time_us);
        }
        frame(&mut read, 9, 1, 3, Some(3 << 20));
        frame(&mut read, 11, 4, 4, None);
        Sheet::of(take(), &read)
    }

    /// An input waits for the frame the app says followed it, until that was drawn. Where none did,
    /// or none that is on the time line, that is what is told.
    #[test]
    fn an_input_is_answered_by_the_frame_that_followed_it() {
        let sheet = sheet();
        let inputs = sheet.tracks.inputs().iter();
        let told: Vec<_> = inputs.map(|one| (one.answer, one.drawn_us())).collect();
        let drawn = |idle_us| Answer::Drawn {
            segment: 2,
            ended_us: 41_000.0,
            idle_us,
        };
        assert_eq!(
            told,
            [
                (drawn(400.0 + 38_500.0), 40_400.0),
                (drawn(100.0 + 38_500.0), 40_100.0),
                (drawn(50.0 + 38_500.0), 0.0),
                (Answer::Frame(11), 0.0),
                (Answer::Nothing, 0.0)
            ]
        );
    }

    /// Owners that are at work keep an input waiting; those that do nothing do not for longer than
    /// five seconds, whatever else has the window turn meanwhile.
    ///
    /// Red-check:
    /// ```diff
    /// src/tracks.rs
    /// -        first + self.idle[place] - self.idle[next]
    /// +        first
    /// ```
    #[test]
    fn an_input_that_changed_nothing_does_not_wait_for_a_later_frame() {
        // A turn of six seconds; a turn every 90 ms for 5.4 s.
        let mut worked = vec![(0, 6_000_000.0)];
        worked.extend((0..60).map(|turn| (6_000_000 + turn * 90_000, 100.0)));
        let last = worked.len() as u64;
        let mut read = read_of(&worked);
        input(&mut read, 1, InputKind::PointerDown, 500_000);
        frame(&mut read, 9, 1, 1, None);
        input(&mut read, 2, InputKind::PointerDown, 6_000_050);
        frame(&mut read, last + 7, 2, 2, None);
        let sheet = Sheet::of(take(), &read);
        let [during, dead] = sheet.tracks.inputs() else {
            panic!("two inputs");
        };
        assert_eq!(
            during.drawn_us(),
            5_500_100.0,
            "the owners worked all along"
        );
        assert_eq!(dead.drawn_us(), 0.0);
        let Answer::Drawn { idle_us, .. } = dead.answer else {
            panic!("a frame followed it");
        };
        assert_eq!(idle_us, 59.0 * 89_900.0);
    }

    /// What is said of `what`, in the row that it is drawn in.
    fn told(sheet: &Sheet, visible_part: &VisiblePart, x: f64, track: Track) -> Option<String> {
        let y = sheet.top_of_track(track).expect("a row") + 2.0;
        let told = sheet.told_of(sheet.mark_at(visible_part, x, y)?)?;
        Some(format!("{}: {}; {}", told.what, told.value, told.of))
    }

    /// One pixel for a hundred microseconds from the making of the time line on.
    const SHOWN: VisiblePart = VisiblePart {
        from_us: 0.0,
        us_per_px: 100.0,
        top: 0.0,
    };

    /// The rows over the owners' work are the inputs, the engine's and what memory was counted, and
    /// each says what is at a point of it.
    #[test]
    fn a_point_of_a_row_says_what_is_there() {
        let mut sheet = sheet();
        let at = |x, track| told(&sheet, &SHOWN, x, track);
        assert_eq!(
            at(7.0, Track::Input).as_deref(),
            Some(
                "scroll of the mouse: 40.40 ms to the next picture; segment 2, frame 9, no work in \
                 38.90 ms of it"
            ),
            "before the two others that waited for the same picture"
        );
        assert_eq!(
            at(4500.5, Track::Input).as_deref(),
            Some(
                "key down of the mouse: frame 11 came after it; whose work is not on the time line"
            )
        );
        assert_eq!(
            at(4600.5, Track::Input).as_deref(),
            Some("key up of the mouse: no picture since; ")
        );
        assert_eq!(at(4300.0, Track::Input), None);
        let (heap, gpu) = (Track::Memory(Memory::Heap), Track::Memory(Memory::Gpu));
        assert_eq!(
            at(420.0, heap).as_deref(),
            Some("Heap: 5.0 KiB; after segment 2, frame 9, 1.0 KiB less than before")
        );
        assert_eq!(at(10.0, heap).as_deref(), None, "nothing was counted yet");
        assert_eq!(
            at(3000.0, gpu).as_deref(),
            Some("GPU memory: 3.0 MiB; after segment 2, frame 9")
        );
        assert_eq!(sheet.owners_top(), AXIS + 5.0 * ROW);

        assert_eq!(at(4700.0, gpu), None, "past the end of what was recorded");

        // An app that counts no memory has no row of it.
        sheet.tracks = Tracks::default();
        assert_eq!(sheet.top_of_track(heap), None);
        assert_eq!(sheet.owners_top(), AXIS + 3.0 * ROW);
    }

    /// Where two inputs waited at once the later is drawn over the earlier, also for the same picture,
    /// and a press over the moves that share its pixel; a point tells the one that is seen there.
    #[test]
    fn a_point_tells_the_input_that_is_drawn_over_the_others() {
        let mut read = read_of(&[(0, 1.0), (15_000, 100.0), (18_000, 5.0), (20_000, 100.0)]);
        for (seq, (kind, time_us)) in (1..).zip([
            (InputKind::PointerMove, 9990),
            (InputKind::PointerDown, 10_000),
            (InputKind::PointerUp, 12_000),
            (InputKind::PointerMove, 12_010),
            (InputKind::KeyDown, 18_050),
            (InputKind::KeyUp, 18_500),
        ]) {
            input(&mut read, seq, kind, time_us);
        }
        frame(&mut read, 9, 1, 2, None);
        frame(&mut read, 10, 3, 4, None);
        frame(&mut read, 11, 5, 6, None);
        let sheet = Sheet::of(take(), &read);
        let at = |x| told(&sheet, &SHOWN, x, Track::Input).expect("an input");
        assert!(at(100.2).starts_with("pointer down"), "{}", at(100.2));
        assert!(at(110.0).starts_with("pointer down"), "{}", at(110.0));
        assert!(at(130.0).starts_with("pointer up"), "{}", at(130.0));
        assert!(at(170.0).starts_with("pointer up"), "{}", at(170.0));
        assert!(at(181.0).starts_with("key down"), "{}", at(181.0));
        assert!(at(190.0).starts_with("key up"), "{}", at(190.0));
    }

    /// A level that is drawn wider than it lasted is the one a point of it tells.
    #[test]
    fn a_point_tells_the_short_level_that_is_drawn_there() {
        // 6, 5 and 4 KiB after the three: the 6 KiB last 30 µs of a pixel of 100.
        let sheet = Sheet::of(take(), &read_of(&[(0, 100.0), (110, 20.0), (5000, 100.0)]));
        let at = |x| told(&sheet, &SHOWN, x, Track::Memory(Memory::Heap)).expect("a level");
        assert!(at(1.5).starts_with("Heap: 6.0 KiB"), "{}", at(1.5));
        assert!(at(3.0).starts_with("Heap: 5.0 KiB"), "{}", at(3.0));
    }

    /// The chart goes as far as the inputs, those after the last work included.
    #[test]
    fn an_input_after_the_last_work_is_on_the_chart() {
        assert_eq!(sheet().span_us(), Some((600.0, 460_000.0)));
    }

    /// What was held for less than a pixel is seen as one, and what follows is drawn as high as it
    /// is; many that are short of a pixel together leave no hole.
    ///
    /// Red-check:
    /// ```diff
    /// src/tracks.rs
    /// -                short = Some((from, most));
    /// +                let _ = (from, most);
    /// ```
    #[test]
    fn a_short_level_is_seen_and_the_next_keeps_its_height() {
        let drawn = |levels: &[(f64, u64)], until_us| {
            let levels = (1..).zip(levels).map(|(segment, &(from_us, bytes))| Level {
                from_us,
                bytes,
                segment,
            });
            let tracks = Tracks {
                heap: levels.collect(),
                ..Tracks::default()
            };
            let drawn = tracks.levels_drawn(Memory::Heap, &SHOWN, 1000.0, until_us);
            let stretches = drawn
                .iter()
                .map(|(left, right, level)| (*left, *right, level.bytes));
            stretches.collect::<Vec<_>>()
        };
        // A spike of 0.3 px between two levels of two hundred and of a hundred.
        let spike = [(0.0, 1), (20_000.0, 100), (20_030.0, 1)];
        assert_eq!(
            drawn(&spike, 30_000.0),
            [(0.0, 200.0, 1), (200.0, 201.0, 100), (201.0, 300.0, 1)]
        );
        // Four to a pixel.
        let dense: Vec<_> = (0..40)
            .map(|at| (f64::from(at) * 25.0, at as u64))
            .collect();
        let dense = drawn(&dense, 1000.0);
        assert_eq!(dense.len(), 10);
        assert_eq!(dense[0], (0.0, 1.0, 3));
        let joined = dense.windows(2).all(|two| two[0].1 == two[1].0);
        assert!(joined, "{dense:?}");
        assert_eq!(dense[9], (9.0, 10.0, 39));
    }

    /// Stepping on from an input goes to the frame after the one that answered it, and from one
    /// that nothing on the time line answered to the frames beside it in time.
    #[test]
    fn an_input_stands_by_the_frame_that_answered_it() {
        let mut sheet = sheet();
        // A segment that did nothing but turn is passed over, and here all did.
        let worked = sheet.segments.iter().map(|segment| {
            let mut segment = Segment::clone(segment);
            let mut painted = segment.bars[0];
            painted.kind = WorkKind::Paint;
            segment.bars.insert(0, painted);
            Arc::new(segment)
        });
        sheet.segments = worked.collect();
        let input = |seq| Mark {
            take: take(),
            what: MarkTarget::Input { seq },
        };
        let beside = |seq, on| {
            let mark = sheet.frame_beside(Some(input(seq)), on)?;
            Some(sheet.segment_of(mark)?.number)
        };
        assert_eq!((beside(2, false), beside(2, true)), (Some(1), Some(3)));
        let segment = sheet.segment_of(input(2)).map(|segment| segment.number);
        assert_eq!(segment, Some(2));
        assert_eq!((beside(5, false), beside(5, true)), (Some(3), None));
        // One that was let go was before all that is kept.
        assert_eq!((beside(0, false), beside(0, true)), (None, Some(1)));
        assert_eq!(sheet.segment_of(input(5)), None);
    }
}
