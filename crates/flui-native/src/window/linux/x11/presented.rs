//! When the X server showed a window's frame, as the Present extension's
//! `CompleteNotify` tells it: the number the GPU driver gave the present, and
//! the refresh it was shown at (`ust`, microseconds of the server's monotonic
//! clock).
//!
//! The driver presents the pixmap of each frame from its own swap chain, and
//! the server tells the completion to everyone who selected the window's
//! Present events, the host among them. A completion names no frame, only the
//! driver's number, so [`PresentsInFlight`] keeps the frame of each present by
//! the number its swap chain gives it: Mesa numbers the presents of a chain
//! from 1, and the renderer counts them
//! ([`SwapChainStatistics::Presents`](flui_platform::SwapChainStatistics::Presents)).
//! A driver that numbers otherwise is found out by a completion no present of
//! the window answers to, and the window then reports nothing.
//!
//! A window no compositing manager redirects is shown at that refresh. One
//! that is redirected is copied into the window's own picture then, which the
//! compositor puts on the screen at its next pass, so its window says the
//! report is emulated (`support::capabilities`).
//!
//! The refresh's number (`msc`) is not read: the server counts it on its own
//! where no display times the window (Xwayland once per present, and a window
//! on no output once a second), so two of them measure no refresh period.

#![forbid(unsafe_code)]

use std::collections::VecDeque;
use std::time::Duration;

use flui_foundation::FrameStamp;

/// How many presents a window keeps until the server completes them: more
/// than the images of any swap chain, so the driver holds no older one.
const PRESENTS_KEPT: usize = 16;

/// A present the renderer made and the server has not completed.
#[derive(Debug, Clone, Copy)]
struct InFlight {
    /// The driver's number: the present's place in its swap chain, from 1.
    number: u32,
    /// The frame it shows, `None` for one that shows no frame of the window.
    frame: Option<FrameStamp>,
    /// When the renderer handed it over, on the monotonic clock.
    handed_over: Duration,
}

/// A completion the server sent, as `PresentCompleteNotify` carries it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Completion {
    /// The driver's number of the present.
    pub(crate) serial: u32,
    /// The present reached the window. One the driver replaced before its
    /// refresh is completed too, as skipped.
    pub(crate) taken: bool,
    /// When the refresh it was taken at began, on the server's monotonic
    /// clock.
    pub(crate) ust: Duration,
}

/// What a completion says of the window's presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// No frame of the window reached it: the present was skipped, showed no
    /// frame of the window, or was done with before.
    NoFrame,
    /// The window holds this frame.
    Frame(Shown),
    /// The driver numbers its presents its own way: no completion of the
    /// window names one, this one and every later one.
    Foreign,
}

/// A frame the server says it put into the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Shown {
    /// The frame its present carried.
    pub(crate) frame: FrameStamp,
    /// When, on the monotonic clock: the refresh its completion names, held
    /// between the present's hand-over and the reading the completion was
    /// heard at. A present that waits for no refresh is stamped with an
    /// earlier one, and a server on another machine has another clock.
    pub(crate) at: Duration,
}

/// Whether the driver's numbers are the swap chain's own, from 1.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum Numbering {
    /// The first present has not completed yet.
    #[default]
    Unknown,
    /// A completion was of the first present: each chain counts from 1.
    PerChain,
    /// A completion had a number no present has: none names a present.
    Foreign,
}

/// The presents a window's swap chains made and the server has not completed,
/// oldest first.
///
/// The server takes a window's presents in the order they were made in: those
/// of a swap chain the renderer replaced come before those of the next. So a
/// completion is of the oldest present of its number, and once one is taken the
/// presents before it are done with: two chains count alike, and the order
/// tells them apart. A skipped present is completed as the one that replaces it
/// arrives, which may be before an older one is taken, so it ends itself alone.
///
/// Two orders name another frame, one refresh off, and right themselves at the
/// next present: the first presents of a chain that waits for no refresh may
/// overtake the last of one that does, and a driver that drops the presents of
/// a chain it destroys leaves one that no completion answers.
#[derive(Debug, Default)]
pub(crate) struct PresentsInFlight {
    numbering: Numbering,
    presents: VecDeque<InFlight>,
    /// The highest number a present of the window has had.
    highest: u32,
}

impl PresentsInFlight {
    /// The renderer hands over the present that follows the `made` ones of its
    /// swap chain, which shows `frame`, at the monotonic clock's `now`.
    pub(crate) fn presenting(&mut self, made: u64, frame: Option<FrameStamp>, now: Duration) {
        if self.numbering == Numbering::Foreign {
            return;
        }
        if self.presents.len() == PRESENTS_KEPT {
            self.presents.pop_front();
        }
        let number = serial_after(made);
        self.highest = self.highest.max(number);
        self.presents.push_back(InFlight {
            number,
            frame,
            handed_over: now,
        });
    }

    /// The server completed a present, heard at the monotonic clock's `now`.
    pub(crate) fn completed(&mut self, completion: Completion, now: Duration) -> Answer {
        let position = self
            .presents
            .iter()
            .position(|present| present.number == completion.serial);
        if !self.driver_counts_per_chain(completion, position.is_some()) {
            self.numbering = Numbering::Foreign;
            self.presents = VecDeque::new();
            return Answer::Foreign;
        }
        let Some(position) = position else {
            return Answer::NoFrame;
        };
        if completion.serial == FIRST {
            self.numbering = Numbering::PerChain;
        }
        if !completion.taken {
            self.presents.remove(position);
            return Answer::NoFrame;
        }
        let present = self.presents.drain(..=position).next_back();
        let shown = present.and_then(|present| {
            Some(Shown {
                frame: present.frame?,
                at: completion.ust.min(now).max(present.handed_over),
            })
        });
        shown.map_or(Answer::NoFrame, Answer::Frame)
    }

    /// Whether `completion`, of a present the window keeps (`kept`) or not,
    /// can be of a driver that counts the presents of each swap chain from 1.
    /// The window's first present is then taken before any other, and no
    /// number is higher than those its presents had.
    fn driver_counts_per_chain(&self, completion: Completion, kept: bool) -> bool {
        match self.numbering {
            Numbering::Foreign => false,
            Numbering::Unknown => kept && (completion.serial == FIRST || !completion.taken),
            Numbering::PerChain => kept || completion.serial <= self.highest,
        }
    }

    /// Whether the driver may number its presents as the window counts them:
    /// not once a completion showed it does not.
    pub(crate) fn may_name_frames(&self) -> bool {
        self.numbering != Numbering::Foreign
    }
}

/// The driver's number of a swap chain's first present.
const FIRST: u32 = 1;

/// The driver's number of the present after `made` others of its swap chain:
/// the low half of the count, as the protocol's 32-bit serial carries it.
fn serial_after(made: u64) -> u32 {
    u32::try_from(made.saturating_add(1) & u64::from(u32::MAX))
        .expect("BUG: a number masked to 32 bits fits a u32")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(epoch: u64) -> FrameStamp {
        FrameStamp::new(
            flui_foundation::PresentationAddress {
                ui_runtime_id: flui_foundation::UiRuntimeId::new(1),
                presentation_id: flui_foundation::PresentationId::new(1),
            },
            flui_foundation::FrameEpoch::from_raw(epoch),
            flui_foundation::SurfaceGeneration::from_raw(1),
        )
    }

    const fn ms(millis: u64) -> Duration {
        Duration::from_millis(millis)
    }

    /// Present `serial` taken at the refresh that began at `ust` ms.
    const fn taken(serial: u32, ust: u64) -> Completion {
        Completion {
            serial,
            taken: true,
            ust: ms(ust),
        }
    }

    /// Present `serial` replaced before its refresh, at `ust` ms.
    const fn skipped(serial: u32, ust: u64) -> Completion {
        Completion {
            taken: false,
            ..taken(serial, ust)
        }
    }

    /// The answer that names frame `epoch`, shown at `at` ms.
    fn shows(epoch: u64, at: u64) -> Answer {
        Answer::Frame(Shown {
            frame: frame(epoch),
            at: ms(at),
        })
    }

    /// Each completion names the frame its own present carried, not the
    /// newest one: several are in flight, one that shows no frame of the
    /// window reports nothing, and a repeat finds nothing.
    #[test]
    fn a_completed_present_reports_the_frame_it_carried() {
        let mut presents = PresentsInFlight::default();
        for made in 0..3 {
            presents.presenting(made, Some(frame(10 + made)), ms(1000 + made));
        }
        presents.presenting(3, None, ms(1003));
        presents.presenting(4, Some(frame(14)), ms(1004));

        for (completion, answer, why) in [
            (taken(1, 1016), shows(10, 1016), "the first"),
            (skipped(2, 1033), Answer::NoFrame, "skipped"),
            (taken(3, 1033), shows(12, 1033), "the one that replaced it"),
            (taken(3, 1050), Answer::NoFrame, "a repeat"),
            (taken(4, 1050), Answer::NoFrame, "no frame of the window"),
            (taken(5, 1066), shows(14, 1066), "the last"),
        ] {
            let now = completion.ust + ms(1);
            assert_eq!(presents.completed(completion, now), answer, "{why}");
        }
    }

    /// The server completes a present another replaced as that one arrives,
    /// before the older one on its way to the screen: each still names its
    /// own frame, the window's first present included.
    #[test]
    fn a_skipped_present_ends_itself_alone() {
        let mut presents = PresentsInFlight::default();
        for made in 0..3 {
            presents.presenting(made, Some(frame(10 + made)), ms(1000 + made));
        }
        for (completion, answer) in [
            (skipped(2, 1003), Answer::NoFrame),
            (taken(1, 1016), shows(10, 1016)),
            (taken(3, 1033), shows(12, 1033)),
        ] {
            assert_eq!(presents.completed(completion, ms(1034)), answer);
        }
    }

    /// A swap chain the renderer replaces numbers its presents from 1 again:
    /// those of the old one still in flight complete first, and a number both
    /// chains gave is the older chain's until that one is done with.
    #[test]
    fn a_replaced_swap_chain_numbers_its_presents_again() {
        let mut presents = PresentsInFlight::default();
        for made in 0..3 {
            presents.presenting(made, Some(frame(10 + made)), ms(1000));
        }
        assert_eq!(
            presents.completed(taken(1, 1016), ms(1017)),
            shows(10, 1016)
        );
        for made in 0..3 {
            presents.presenting(made, Some(frame(20 + made)), ms(1018));
        }
        for (serial, epoch) in [(2, 11), (3, 12), (1, 20), (2, 21), (3, 22)] {
            assert_eq!(
                presents.completed(taken(serial, 1033), ms(1034)),
                shows(epoch, 1033)
            );
        }
    }

    /// The presents before a taken one are done with, completed or not: a
    /// driver drops what a swap chain it destroys still had, and the next
    /// chain's present of the same number is the one that is shown.
    #[test]
    fn a_taken_present_ends_the_ones_before_it() {
        let mut presents = PresentsInFlight::default();
        for (made, epoch) in [(0, 10), (1, 11), (0, 20), (1, 21)] {
            presents.presenting(made, Some(frame(epoch)), ms(1000));
        }
        for (serial, epoch) in [(1, 10), (1, 20), (2, 21)] {
            assert_eq!(
                presents.completed(taken(serial, 1016), ms(1017)),
                shows(epoch, 1016)
            );
        }
    }

    /// A driver that numbers its presents its own way is found out by the
    /// first completion that cannot be of a chain counted from 1: no
    /// completion names a frame from then on, and nothing is kept for it.
    #[test]
    fn a_driver_that_numbers_otherwise_reports_nothing() {
        let first_named = [taken(1, 1016), taken(2, 1016)];
        let cases: [(&str, &[u64], &[Completion], Completion); 4] = [
            ("numbers from 0", &[0], &[], taken(0, 1016)),
            ("its first is the second", &[0, 1], &[], taken(2, 1016)),
            ("numbers of its own", &[0, 1], &[], skipped(7, 1016)),
            (
                "counts on across swap chains",
                &[0, 1, 0],
                &first_named,
                taken(3, 1033),
            ),
        ];
        for (driver, made, named, gives_away) in cases {
            let mut presents = PresentsInFlight::default();
            for &made in made {
                presents.presenting(made, Some(frame(made)), ms(1000));
            }
            for &completion in named {
                let answer = presents.completed(completion, ms(1017));
                assert!(matches!(answer, Answer::Frame(_)), "{driver}: {answer:?}");
            }
            assert!(presents.may_name_frames(), "{driver}: not known yet");
            assert_eq!(
                presents.completed(gives_away, ms(1034)),
                Answer::Foreign,
                "{driver}"
            );
            assert!(!presents.may_name_frames(), "{driver}");
            presents.presenting(1, Some(frame(9)), ms(1035));
            assert_eq!(presents.presents.len(), 0, "{driver}: nothing is kept");
            for serial in 1..=4 {
                assert_eq!(
                    presents.completed(taken(serial, 1050), ms(1051)),
                    Answer::Foreign,
                    "{driver}"
                );
            }
        }
    }

    /// A frame is shown after its hand-over and before its completion is
    /// heard, whatever the stamp: a present that waits for no refresh is
    /// stamped with an earlier one, long before it after a pause, and a
    /// server on another machine reads another clock.
    #[test]
    fn a_frame_is_shown_between_its_hand_over_and_the_reading() {
        for (ust, at) in [(1990, 2000), (2010, 2010), (3, 2000), (900_000, 2020)] {
            let mut presents = PresentsInFlight::default();
            presents.presenting(0, Some(frame(1)), ms(2000));
            assert_eq!(
                presents.completed(taken(1, ust), ms(2020)),
                shows(1, at),
                "stamped {ust}"
            );
        }
    }

    /// A driver that presents without the extension completes nothing: the
    /// window keeps the newest presents and no more, and the serial of a
    /// present past the 32 bits of the protocol is the low half of its count.
    #[test]
    fn presents_nobody_completes_are_bounded() {
        let mut presents = PresentsInFlight::default();
        for made in 0..1000 {
            presents.presenting(made, Some(frame(made)), ms(1000));
        }
        assert_eq!(presents.presents.len(), PRESENTS_KEPT);
        assert_eq!(serial_after(0), FIRST);
        assert_eq!(serial_after(u64::from(u32::MAX) - 1), u32::MAX);
        assert_eq!(serial_after(u64::from(u32::MAX)), 0);
        assert_eq!(serial_after(u64::from(u32::MAX) + 1), 1);
    }
}
