//! The rows over the owners' work on the chart of a time line: the inputs with the pictures that
//! answered them, the engine's steps, and the memory the app held.

use std::sync::Arc;

use flui_driver::protocol::input::InputKind;
use flui_driver::time_line::{Bar, Input, Lane, Segment};

/// One of the rows that stay over those of the owners' work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Track {
    /// Each input, for as long as it waited for its picture.
    Input,
    /// The steps of the raster, or the passes of the GPU.
    Engine(Lane),
    /// The Rust heap after each segment.
    Heap,
    /// What the GPU held after each frame.
    GpuMemory,
}

impl Track {
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Input => "Input",
            Self::Engine(Lane::Gpu) => "GPU",
            Self::Engine(_) => "Raster",
            Self::Heap => "Heap",
            Self::GpuMemory => "GPU memory",
        }
    }
}

/// How long the owners may rest between an input and the segment whose frame answers it, in
/// microseconds: what comes later came of something else, as an input that changed nothing has no
/// answer.
const REST: f64 = 100_000.0;

/// One input, and what answered it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Answered {
    pub(crate) input: Input,
    /// The number of the segment whose frame was the first after it, and when that was drawn as far
    /// as the engine has told; `None` where the owners rested first.
    pub(crate) by: Option<(u64, f64)>,
}

impl Answered {
    /// When the picture that answered it was drawn, or when it came where none did.
    pub(crate) fn ended_us(&self) -> f64 {
        self.by
            .map_or(self.input.began_us as f64, |(_, ended)| ended)
            .max(self.input.began_us as f64)
    }

    /// How long it is drawn: a pointer that only moves tells one place after another, and each is
    /// drawn as a point.
    pub(crate) fn drawn_us(&self) -> f64 {
        if self.input.kind == InputKind::PointerMove {
            0.0
        } else {
            self.ended_us() - self.input.began_us as f64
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
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Tracks {
    /// Oldest first.
    inputs: Arc<[Answered]>,
    heap: Arc<[Level]>,
    gpu_memory: Arc<[Level]>,
}

impl Tracks {
    /// The `inputs` and the memory of `segments`; `began` is for each of these no earlier than for
    /// the one before it.
    pub(crate) fn of(
        inputs: impl Iterator<Item = Input>,
        segments: &[Arc<Segment>],
        began: impl Fn(usize) -> f64,
    ) -> Self {
        let levels = |held: fn(&Segment) -> Option<u64>| {
            let mut last = f64::NEG_INFINITY;
            let levels = segments.iter().filter_map(|segment| {
                last = last.max(worked_until(segment)?);
                Some(Level {
                    from_us: last,
                    bytes: held(segment)?,
                    segment: segment.number,
                })
            });
            levels.collect()
        };
        // Both rise, so the first segment after an input is none before the last one's.
        let mut next = 0;
        let answered = inputs.map(|input| {
            while next < segments.len() && began(next) < input.began_us as f64 {
                next += 1;
            }
            Answered {
                input,
                by: answer(input, &segments[next..]),
            }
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
        let memory = [Track::Heap, Track::GpuMemory];
        let counted = memory
            .into_iter()
            .filter(|&track| !self.levels(track).is_empty());
        always.into_iter().chain(counted)
    }

    pub(crate) fn inputs(&self) -> &[Answered] {
        &self.inputs
    }

    /// The input numbered `seq`.
    pub(crate) fn input(&self, seq: u64) -> Option<&Answered> {
        let numbered = |answered: &Answered| answered.input.seq;
        let at = self.inputs.binary_search_by_key(&seq, numbered).ok()?;
        self.inputs.get(at)
    }

    /// What `track` held, from the first moment on; empty for one that is not of memory.
    pub(crate) fn levels(&self, track: Track) -> &[Level] {
        match track {
            Track::Heap => &self.heap,
            Track::GpuMemory => &self.gpu_memory,
            Track::Input | Track::Engine(_) => &[],
        }
    }

    /// The level of `track` that held at `us`.
    pub(crate) fn level_at(&self, track: Track, us: f64) -> Option<&Level> {
        let levels = self.levels(track);
        levels
            .partition_point(|level| level.from_us <= us)
            .checked_sub(1)
            .and_then(|place| levels.get(place))
    }

    /// The place among `track`'s levels of the one that was counted after `segment`.
    pub(crate) fn level_after(&self, track: Track, segment: u64) -> Option<usize> {
        let numbered = |level: &Level| level.segment;
        self.levels(track)
            .binary_search_by_key(&segment, numbered)
            .ok()
    }

    /// The level at `place` of `track` and when the next one followed; `None` where none did.
    pub(crate) fn level(&self, track: Track, place: usize) -> Option<(&Level, Option<f64>)> {
        let levels = self.levels(track);
        let next = levels.get(place + 1).map(|next| next.from_us);
        Some((levels.get(place)?, next))
    }
}

/// When the last of the owners' work in `segment` ended.
fn worked_until(segment: &Segment) -> Option<f64> {
    segment.bars.iter().map(Bar::ended_us).reduce(f64::max)
}

/// The first of `segments`, which all began after `input`, that handed over a frame, unless the
/// owners had [`REST`]ed before it, and when that frame was drawn.
fn answer(input: Input, segments: &[Arc<Segment>]) -> Option<(u64, f64)> {
    let mut busy_until = input.began_us as f64;
    for segment in segments {
        // One that was only begun says nothing yet.
        let Some(((began, _), ended)) = segment.span_us().zip(worked_until(segment)) else {
            continue;
        };
        if began - busy_until > REST {
            return None;
        }
        if segment.epoch.is_some() {
            let steps = segment.first_steps();
            let drawn = steps.map(|step| (step.began_us + step.spent_us) as f64);
            return Some((segment.number, drawn.fold(ended, f64::max)));
        }
        busy_until = busy_until.max(ended);
    }
    None
}

#[cfg(test)]
mod tests {
    use flui_driver::protocol::events::{Event, FrameEvent, FrameRaster, InputEvent};
    use flui_driver::protocol::input::{DeviceClass, JournalEntry};
    use flui_driver::protocol::timeline::{
        FrameFact, FrameFactKind, TimedSpan, Timeline, TimelineJournal, WorkEntry, WorkKind,
    };
    use flui_driver::time_line::TimeLine;

    use crate::work::tests::take;
    use crate::work::{AXIS, Mark, ROW, Sheet, Shown};

    use super::*;

    /// Segments at 1000, 40 000 and 400 000 of 500 µs each, with 4, 6 and 5 KiB of heap after them.
    /// The first only turned; the second handed over frame 9, which the raster drew until 41 000,
    /// and the third frame 10. The GPU held 3 MiB after frame 9.
    ///
    /// A pointer went down at 900 and moved at 950, a wheel turned at 600 and a key at 50 000.
    fn sheet() -> Sheet {
        let window = take().stage.window;
        let mut read = TimeLine::of(window);
        let mut work = Timeline::new(0);
        for (number, began, heap) in [(1, 1000, 4096), (2, 40_000, 6144), (3, 400_000, 5120)] {
            let mut entry = WorkEntry::new(number, number, true);
            entry.push(began, 500.0, WorkKind::Phase, 0, 1);
            entry.heap_bytes = Some(heap);
            work.work.push(entry);
        }
        assert!(read.take(TimelineJournal::Work, work));
        let mut frames = Timeline::new(0);
        for (seq, segment) in [(1, 2), (4, 3)] {
            let mut submitted = FrameFact::new(seq, FrameFactKind::Submitted, segment);
            submitted.segment = Some(segment);
            let mut settled = FrameFact::new(seq + 1, FrameFactKind::Settled, segment);
            settled.frame = Some(segment + 7);
            frames.frames.extend([submitted, settled]);
        }
        let mut steps = FrameFact::new(7, FrameFactKind::Steps, 2);
        steps.spans = vec![TimedSpan::new("draw", 40_600, 400)];
        frames.frames.push(steps);
        assert!(read.take(TimelineJournal::Frames, frames));

        let mut told = FrameEvent::new(window, 9, true);
        let mut raster = FrameRaster::new(400, 0);
        raster.gpu_memory_bytes = Some(3 << 20);
        told.raster = Some(raster);
        read.tell(&Event::WindowFrame(Box::new(told)));
        let inputs = [
            (InputKind::Scroll, 600),
            (InputKind::PointerDown, 900),
            (InputKind::PointerMove, 950),
            (InputKind::KeyDown, 50_000),
        ];
        for (seq, (kind, time_us)) in (1..).zip(inputs) {
            let entry = JournalEntry::new(seq, DeviceClass::Mouse, kind, time_us);
            read.tell(&Event::InputEntryAdded(InputEvent::new(window, entry)));
        }
        Sheet::of(take(), &read)
    }

    /// An input waits for the first frame after it, through the turns that brought none, until that
    /// was drawn; where the owners rested first, nothing came of it.
    ///
    /// Red-check:
    /// ```diff
    /// src/tracks.rs
    /// -        if began - busy_until > REST {
    /// +        if began - busy_until > f64::INFINITY {
    /// ```
    #[test]
    fn an_input_is_answered_by_the_first_frame_after_it() {
        let sheet = sheet();
        let inputs = sheet.tracks.inputs().iter();
        let told: Vec<_> = inputs.map(|one| (one.by, one.drawn_us())).collect();
        let frame = Some((2, 41_000.0));
        assert_eq!(
            told,
            [
                (frame, 40_400.0),
                (frame, 40_100.0),
                (frame, 0.0),
                (None, 0.0)
            ]
        );
    }

    /// The rows over the owners' work are the inputs, the engine's and what memory was counted, and
    /// each says what is at a point of it.
    #[test]
    fn a_point_of_a_row_says_what_is_there() {
        let mut sheet = sheet();
        let shown = Shown {
            from_us: 0.0,
            us_per_px: 100.0,
            top: 0.0,
        };
        let told = |sheet: &Sheet, x: f64, track: Track| {
            let y = sheet.top_of_track(track).expect("a row") + 2.0;
            let told = sheet.told_of(sheet.mark_at(&shown, x, y)?)?;
            Some(format!("{}: {}; {}", told.what, told.value, told.of))
        };
        let at = |x, track| told(&sheet, x, track);
        assert_eq!(
            at(20.0, Track::Input).as_deref(),
            Some("scroll of the mouse: 40.40 ms to its picture; segment 2, frame 9"),
            "the first of three that waited for one picture"
        );
        assert_eq!(
            at(500.0, Track::Input).as_deref(),
            Some("key down of the mouse: no picture came of it; ")
        );
        assert_eq!(at(450.0, Track::Input), None);
        assert_eq!(
            at(420.0, Track::Heap).as_deref(),
            Some("Heap: 6.0 KiB; after segment 2, frame 9, 2.0 KiB more than before")
        );
        assert_eq!(
            at(4100.0, Track::Heap).as_deref(),
            Some("Heap: 5.0 KiB; after segment 3, frame 10, 1.0 KiB less than before")
        );
        assert_eq!(at(5.0, Track::Heap), None, "nothing was counted yet");
        assert_eq!(
            at(3000.0, Track::GpuMemory).as_deref(),
            Some("GPU memory: 3.0 MiB; after segment 2, frame 9")
        );
        assert_eq!(sheet.owners_top(), AXIS + 5.0 * ROW);

        // An app that counts no memory has no row of it.
        sheet.tracks = Tracks::default();
        assert_eq!(sheet.top_of_track(Track::Heap), None);
        assert_eq!(sheet.owners_top(), AXIS + 3.0 * ROW);
    }

    /// Stepping on from an input goes to the frame after the one that answered it.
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
        let input = Mark {
            take: take(),
            segment: 0,
            track: Some(Track::Input),
            index: 2,
        };
        let number = |mark: Option<Mark>| mark.map(|mark| mark.segment);
        assert_eq!(number(sheet.frame_beside(Some(input), true)), Some(3));
        assert_eq!(number(sheet.frame_beside(Some(input), false)), Some(1));
        let segment = sheet.segment_of(input).map(|segment| segment.number);
        assert_eq!(segment, Some(2));
    }
}
