//! How long each frame of a window took, from the moment it was to start until the GPU
//! was done with it: what the next frame's lead is chosen by ([`FrameLead`], ADR-0514).
//!
//! Three tell of one frame: the window's thread starts it, the thread that presents it
//! names it by its stamp, and the GPU's own clock is read some frames later, for the most
//! part. A frame without that last word counts until it was presented.
//!
//! [`FrameLead`]: super::frame_lead::FrameLead

#![forbid(unsafe_code)]

use std::time::Duration;

use flui_foundation::{FrameStamp, GpuFrameTime};
use smallvec::SmallVec;
use web_time::Instant;

use super::frame_lead::{Start, Ticket};

/// How many frames that were presented wait for the word of the GPU.
const AWAIT_GPU: usize = 4;

/// How many are kept, with those that are not presented, some of which never are.
const KEPT: usize = AWAIT_GPU + 2;

/// A frame that started and is not measured yet.
#[derive(Clone, Copy, Debug)]
struct UnmeasuredFrame {
    ticket: Ticket,
    /// When it was to start.
    planned: Instant,
    /// `None` until the window's thread is done with it.
    stamp: Option<FrameStamp>,
    presented: Option<Instant>,
}

/// What a frame took, for [`FrameLead::took`](super::frame_lead::FrameLead::took).
pub(crate) type Took = (Ticket, Duration);

/// Those of a few frames.
pub(crate) type FramesTook = SmallVec<[Took; AWAIT_GPU]>;

/// The frames of one window that are being measured.
#[derive(Debug, Default)]
pub(crate) struct FrameTimes {
    /// The oldest first.
    frames: SmallVec<[UnmeasuredFrame; KEPT]>,
    /// The newest frame named.
    newest: Option<FrameStamp>,
    /// When the GPU was done with the last frame it told of.
    gpu_done: Option<Instant>,
    /// Those measured and not taken yet.
    took: FramesTook,
}

impl FrameTimes {
    /// The window's thread starts a frame, whose time is measured where it was to `start`
    /// at a time. One it started before and gave no stamp has ended with nothing to show.
    pub(crate) fn on_frame_started(&mut self, start: Option<Start>) {
        self.frames.retain(|frame| frame.stamp.is_some());
        if self.frames.len() == KEPT {
            self.frames.remove(0);
        }
        if let Some((ticket, planned)) =
            start.and_then(|start| Some((start.ticket, start.planned?)))
        {
            self.frames.push(UnmeasuredFrame {
                ticket,
                planned,
                stamp: None,
                presented: None,
            });
        }
    }

    /// The frame that started last is not measured.
    #[cfg(any(windows, test))]
    pub(crate) fn exclude_started_frame(&mut self) {
        self.frames.retain(|frame| frame.stamp.is_some());
    }

    /// The window's thread is done with the frame it started, which is `stamp`.
    pub(crate) fn stamped(&mut self, stamp: FrameStamp) {
        self.newest = Some(stamp);
        if let Some(frame) = self.frames.last_mut() {
            frame.stamp.get_or_insert(stamp);
        }
    }

    /// `stamp` is presented at `now`; no frame before it is, any more. One nobody named
    /// yet is the window's thread's own, which draws and presents it in one go.
    pub(crate) fn on_present(&mut self, stamp: FrameStamp, now: Instant) {
        let named = (self.newest)
            .is_some_and(|newest| newest.address == stamp.address && newest.epoch >= stamp.epoch);
        if !named {
            self.stamped(stamp);
        }
        let Some(place) = self.place_of(stamp) else {
            return;
        };
        // A tick draws again what was presented before.
        self.frames[place].presented.get_or_insert(now);
        let mut before = 0..place;
        (self.frames).retain(|frame| before.next().is_none() || frame.presented.is_some());
        let presented = (self.frames.iter()).filter(|frame| frame.presented.is_some());
        if presented.count() > AWAIT_GPU {
            self.oldest_done(None);
        }
    }

    /// How long the GPU took for a frame. It takes them one after another, and tells of
    /// them in their order: one before this it told nothing of.
    pub(crate) fn gpu(&mut self, time: GpuFrameTime) {
        let Some(place) = (self.frames.iter()).position(|frame| {
            frame.presented.is_some() && frame.stamp.is_some_and(|stamp| stamp.epoch == time.epoch)
        }) else {
            return;
        };
        for _ in 0..place {
            self.oldest_done(None);
        }
        self.oldest_done(Some(time.gpu));
    }

    /// What the frames took that were measured since the last call.
    pub(crate) fn take(&mut self) -> FramesTook {
        std::mem::take(&mut self.took)
    }

    fn place_of(&self, stamp: FrameStamp) -> Option<usize> {
        (self.frames.iter()).position(|frame| frame.stamp == Some(stamp))
    }

    /// The oldest frame is done, after so long on the GPU where that was told.
    fn oldest_done(&mut self, gpu: Option<Duration>) {
        let frame = self.frames.remove(0);
        let Some(presented) = frame.presented else {
            return;
        };
        let done = match gpu {
            Some(gpu) => {
                let began = (self.gpu_done).map_or(presented, |free| free.max(presented));
                let done = began + gpu;
                self.gpu_done = Some(done);
                done
            }
            None => presented,
        };
        let took = done.saturating_duration_since(frame.planned);
        self.took.push((frame.ticket, took));
    }
}

#[cfg(test)]
mod tests {
    use flui_foundation::{
        FrameEpoch, PresentationAddress, PresentationId, SurfaceGeneration, UiRuntimeId,
    };

    use super::*;

    /// What a window is told of its frames, in milliseconds.
    #[derive(Clone, Copy, Debug)]
    enum FrameReading {
        /// A frame starts that was to at this time.
        Starts(u64),
        /// One starts whose time is not to be learned from, or a frame of an application
        /// that draws by itself.
        StartsUnmeasured,
        /// The one that started waits before it is presented.
        HeldBack,
        /// The window's thread is done with the frame of this epoch.
        Drawn(u64),
        Presents(u64, u64),
        /// The time the GPU took for it.
        Gpu(u64, u64),
    }
    use FrameReading::{Drawn, Gpu, HeldBack, Presents, Starts, StartsUnmeasured};

    fn frame(epoch: u64) -> FrameStamp {
        let address = PresentationAddress {
            ui_runtime_id: UiRuntimeId::new(1),
            presentation_id: PresentationId::new(1),
        };
        FrameStamp::new(
            address,
            FrameEpoch::from_raw(epoch),
            SurfaceGeneration::ZERO,
        )
    }

    fn ticket(number: u32) -> Ticket {
        Ticket {
            number,
            after_rest: false,
        }
    }

    /// The frames that `frame_readings` measures, as the number of the start and milliseconds.
    fn measured(frame_readings: &[FrameReading]) -> Vec<(u32, u64)> {
        let (mut times, origin) = (FrameTimes::default(), Instant::now());
        let at = |ms| origin + Duration::from_millis(ms);
        let mut started = 0;
        let mut took = Vec::new();
        for &told in frame_readings {
            match told {
                Starts(planned) => {
                    started += 1;
                    times.on_frame_started(Some(Start {
                        ticket: ticket(started),
                        due: None,
                        planned: Some(at(planned)),
                        follows: None,
                    }));
                }
                StartsUnmeasured => {
                    started += 1;
                    times.on_frame_started(None);
                }
                HeldBack => times.exclude_started_frame(),
                Drawn(epoch) => times.stamped(frame(epoch)),
                Presents(epoch, now) => times.on_present(frame(epoch), at(now)),

                Gpu(epoch, ms) => times.gpu(GpuFrameTime::new(
                    FrameEpoch::from_raw(epoch),
                    Duration::from_millis(ms),
                )),
            }
            let ms = |took: Duration| u64::try_from(took.as_millis()).unwrap();
            took.extend((times.take().iter()).map(|(ticket, took)| (ticket.number, ms(*took))));
            assert!(times.frames.len() <= KEPT, "{}", times.frames.len());
        }
        took
    }

    /// A frame counts from when it was to start until the GPU is done with it, whichever
    /// thread presents it, whatever comes between, and once.
    /// Red-check: count the GPU's time from the present, where the frame before it was
    /// still being drawn, and the second frame took 6 ms less.
    /// ```diff
    /// src/owner/frame_times.rs
    /// -                let began = (self.gpu_done).map_or(presented, |free| free.max(presented));
    /// +                let began = presented;
    /// ```
    /// Or take a tick's present for the frame's, and it took 10 more.
    /// ```diff
    /// src/owner/frame_times.rs
    /// -        self.frames[place].presented.get_or_insert(now);
    /// +        self.frames[place].presented = Some(now);
    /// ```
    /// Or measure one that waited for its window's size, and the frames after a resize start
    /// too early.
    /// ```diff
    /// src/owner/frame_times.rs
    ///  pub(crate) fn exclude_started_frame(&mut self) {
    /// -        self.frames.retain(|frame| frame.stamp.is_some());
    /// ```
    #[test]
    fn a_frame_takes_until_the_gpu_is_done_with_it() {
        type Row<'a> = (&'a str, &'a [FrameReading], &'a [(u32, u64)]);
        let rows: [Row<'_>; 11] = [
            (
                "one",
                &[Starts(0), Drawn(1), Presents(1, 3), Gpu(1, 4)],
                &[(1, 7)],
            ),
            (
                "the GPU takes them one after another",
                &[
                    Starts(0),
                    Drawn(1),
                    Presents(1, 2),
                    Starts(3),
                    Drawn(2),
                    Presents(2, 5),
                    Gpu(1, 9),
                    Gpu(2, 9),
                ],
                &[(1, 11), (2, 17)],
            ),
            (
                "a tick shows it again",
                &[
                    Starts(0),
                    Drawn(1),
                    Presents(1, 3),
                    Presents(1, 13),
                    Gpu(1, 4),
                ],
                &[(1, 7)],
            ),
            (
                "the window's thread presents it itself",
                &[Starts(0), Presents(1, 3), Drawn(1), Gpu(1, 4)],
                &[(1, 7)],
            ),
            (
                "one is drawn while another starts",
                &[
                    Starts(0),
                    Drawn(1),
                    Starts(5),
                    Presents(1, 6),
                    Drawn(2),
                    Gpu(1, 1),
                    Presents(2, 9),
                    Gpu(2, 1),
                ],
                &[(1, 7), (2, 5)],
            ),
            (
                "a frame gives way to the next",
                &[
                    Starts(0),
                    Drawn(1),
                    Starts(5),
                    Drawn(2),
                    Presents(2, 9),
                    Presents(1, 9),
                    Gpu(1, 1),
                    Gpu(2, 1),
                ],
                &[(2, 5)],
            ),
            (
                "nothing is drawn of it",
                &[
                    Starts(0),
                    Starts(5),
                    Drawn(1),
                    Starts(7),
                    Drawn(2),
                    Presents(2, 9),
                    Gpu(2, 1),
                ],
                &[(3, 3)],
            ),
            (
                "the GPU tells nothing of one",
                &[
                    Starts(0),
                    Drawn(1),
                    Presents(1, 3),
                    Starts(10),
                    Drawn(2),
                    Presents(2, 13),
                    Gpu(2, 4),
                ],
                &[(1, 3), (2, 7)],
            ),
            (
                "nothing is drawn of one, and the next is not measured",
                &[
                    Starts(0),
                    StartsUnmeasured,
                    Drawn(1),
                    Presents(1, 13),
                    Gpu(1, 4),
                ],
                &[],
            ),
            (
                "one is not measured",
                &[
                    Starts(0),
                    Drawn(1),
                    Presents(1, 3),
                    StartsUnmeasured,
                    Drawn(2),
                    Presents(2, 13),
                    Gpu(1, 4),
                    Gpu(2, 4),
                ],
                &[(1, 7)],
            ),
            (
                "one is held back while the GPU draws the one before",
                &[
                    Starts(0),
                    Drawn(1),
                    Presents(1, 3),
                    Starts(10),
                    HeldBack,
                    Drawn(2),
                    Gpu(1, 4),
                    Presents(2, 17),
                    Gpu(2, 4),
                    Starts(20),
                    Drawn(3),
                    Presents(3, 23),
                    Gpu(3, 4),
                ],
                &[(1, 7), (3, 7)],
            ),
        ];
        for (named, told, took) in rows {
            assert_eq!(measured(told), took, "{named}");
        }
    }

    /// Where the GPU has no clock, a frame counts until its present, a few frames later.
    /// Red-check: wait for the word of the GPU, and no frame is measured.
    /// ```diff
    /// src/owner/frame_times.rs
    /// -        if presented.count() > AWAIT_GPU {
    /// -            self.oldest_done(None);
    /// -        }
    /// ```
    #[test]
    fn a_gpu_without_a_clock_is_not_waited_for() {
        let frame_readings: Vec<_> = (1..=9)
            .flat_map(|frame| {
                [
                    Starts(frame * 10),
                    Drawn(frame),
                    Presents(frame, frame * 10 + 3),
                ]
            })
            .collect();
        assert_eq!(
            measured(&frame_readings),
            [1, 2, 3, 4, 5].map(|frame| (frame, 3))
        );
    }

    /// Frames of which none is presented, as a covered window's, are not kept.
    /// Red-check: keep each until a later one is presented.
    /// ```diff
    /// src/owner/frame_times.rs
    /// -        if self.frames.len() == KEPT {
    /// -            self.frames.remove(0);
    /// -        }
    /// ```
    #[test]
    fn frames_that_are_not_presented_are_given_up() {
        let unseen = (1..100).flat_map(|frame| [Starts(frame * 10), Drawn(frame)]);
        let frame_readings: Vec<_> =
            (unseen.chain([Starts(1000), Drawn(100), Presents(100, 1003), Gpu(100, 4)])).collect();
        assert_eq!(measured(&frame_readings), [(100, 7)]);
    }

    /// Red-check: take the GPU's time of a frame it does not name, as of one of an application
    /// that was started again and counts from one.
    /// ```diff
    /// src/owner/frame_times.rs
    /// -            frame.presented.is_some() && frame.stamp.is_some_and(|stamp| stamp.epoch == time.epoch)
    /// +            frame.presented.is_some() && frame.stamp.is_some()
    /// ```
    #[test]
    fn a_time_of_a_frame_nobody_knows_is_not_taken() {
        assert_eq!(measured(&[Gpu(1, 4), Starts(0), Drawn(1), Gpu(1, 4)]), []);
        assert_eq!(
            measured(&[Starts(0), Drawn(1), Presents(1, 3), Gpu(2, 4)]),
            []
        );
    }
}
