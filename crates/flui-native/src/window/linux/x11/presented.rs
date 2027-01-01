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
//! the window answers to, or by the completions that go by with none of a
//! first present, and the window then reports nothing.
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

use flui_foundation::{FrameLatency, FrameStamp};

use crate::owner::chain_presents::ChainPresents;

/// How many presents a window keeps until the server completes them: more
/// than the images of any swap chain, so the driver holds no older one.
const PRESENTS_KEPT: usize = 16;

/// How many presents may be taken before the window's first one tells its
/// number: those of a second at 240 Hz, the longest the server holds a present
/// back that waits for no screen.
const PASSES_KEPT: usize = 240;

/// How many presents a window's renderer has handed over, those of every swap
/// chain it had together: a present is named by the count it made.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PresentCount(pub(super) u64);

/// A present the renderer made and the server has not completed.
#[derive(Debug, Clone, Copy)]
struct InFlight {
    /// The present, of every swap chain together.
    count: PresentCount,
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
    /// The window was on the screen then. The server takes the presents of one
    /// that is not too, and copies them nowhere.
    pub(crate) mapped: bool,
    /// When the refresh it was taken at began, on the server's monotonic
    /// clock.
    pub(crate) ust: Duration,
}

/// What a completion says of the window's presents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Answer {
    /// No present of the window reached it: this one was skipped, so the one
    /// that replaced it is still to come, or was done with before. Or one did,
    /// and the first present, which it passed by, has yet to tell whose the
    /// numbers are ([`Numbering::FirstPassed`]).
    Nothing,
    /// The window holds this present, and each one before it is done with.
    Taken {
        present: PresentCount,
        /// The frame it put on the screen, `None` for one that carried no frame
        /// of the window or reached one that was not on it.
        frame: Option<ShownFrame>,
    },
    /// The driver numbers its presents its own way: no completion of the
    /// window names one, this one and every later one.
    Foreign,
}

/// A frame the server says it put into the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShownFrame {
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
    /// Later presents were taken, and the first one not named yet: it was
    /// skipped, or waits for the server's own clock of one tick a second, which
    /// times a present made before the window was on a screen. `by` is the
    /// answer to the last that passed it, given once the first tells that the
    /// numbers are the window's. After [`PASSES_KEPT`] of them the numbers are
    /// the driver's own.
    FirstPassed { by: Answer, passes: usize },
    /// A completion was of the first present: each chain counts from 1.
    PerChain,
    /// A completion had a number no present has, or the server tells of none: none names a
    /// present.
    Foreign,
}

/// The presents a window's swap chains made and the server has not completed,
/// oldest first.
///
/// The server takes a window's presents in the order they were made in: those
/// of a swap chain the renderer replaced come before those of the next. So a
/// completion is of the oldest present of its number, and once one is taken the
/// presents before it are done with: two chains count alike, and the order
/// tells them apart. A skipped present has no place in that order: Xorg
/// completes it as the one that replaces it arrives, or at the refresh both
/// waited for, and where it times that refresh itself (Xvfb, a VNC server) each
/// of the two by its own timer, so the older one may tell last. It ends itself
/// alone.
///
/// Two orders name another frame, one refresh off, and right themselves at the
/// next present: the first presents of a chain that waits for no refresh may
/// overtake the last of one that does, and a driver that drops the presents of
/// a chain it destroys leaves one that no completion answers.
#[derive(Debug, Default)]
pub(crate) struct PresentsInFlight {
    numbering: Numbering,
    handed_over: PresentCount,
    presents: VecDeque<InFlight>,
    /// The highest number a present of the window has had.
    highest: u32,
    /// The presents of the renderer's swap chain, not those of the chain before it;
    /// `None` while it has none.
    chain: Option<ChainPresents>,
    /// When the refresh began that took the last present taken.
    refreshed: Option<Duration>,
}

impl PresentsInFlight {
    /// The presents of a window whose server tells of none.
    #[cfg(x11_host)]
    pub(crate) fn untold() -> Self {
        Self {
            numbering: Numbering::Foreign,
            ..Self::default()
        }
    }

    /// The renderer hands over the present that follows the `made` ones of its
    /// swap chain, which shows `frame`, at the monotonic clock's `now`.
    pub(crate) fn presenting(&mut self, made: u64, frame: Option<FrameStamp>, now: Duration) {
        if let Some(chain) = &mut self.chain {
            chain.on_present_started(made.saturating_add(1));
        }
        if self.numbering == Numbering::Foreign {
            return;
        }
        if self.presents.len() == PRESENTS_KEPT {
            self.presents.pop_front();
        }
        let number = serial_of(made.saturating_add(1));
        self.highest = self.highest.max(number);
        self.handed_over.0 += 1;
        self.presents.push_back(InFlight {
            count: self.handed_over,
            number,
            frame,
            handed_over: now,
        });
    }

    /// The renderer has another swap chain, which holds `latency` presents and
    /// made none, or no chain.
    pub(crate) fn swap_chain(&mut self, latency: Option<FrameLatency>) {
        self.chain = latency.map(ChainPresents::new);
    }

    /// The renderer's swap chain, with the presents made on it that wait for the server to
    /// complete them. `None` also for a window whose driver's completions name none of its
    /// presents: it has nothing to wait for, so its frames start and the driver holds them.
    pub(crate) fn chain(&self) -> Option<ChainPresents> {
        (self.chain).filter(|_| self.numbering == Numbering::PerChain)
    }

    /// When the refresh of the newest present taken began, on the server's monotonic
    /// clock.
    pub(crate) fn refreshed(&self) -> Option<Duration> {
        self.refreshed
    }

    /// The server completed a present, heard at the monotonic clock's `now`.
    pub(crate) fn completed(&mut self, completion: Completion, now: Duration) -> Answer {
        if completion.taken {
            // The kernel stamps the first line of a picture, and the server may tell of it
            // in the blank before: the refresh began by the moment it is heard of.
            self.refreshed = Some(completion.ust.min(now));
        }
        let position = self
            .presents
            .iter()
            .position(|present| present.number == completion.serial);
        if !self.may_be_of_a_chain(completion, position.is_some()) {
            self.numbering = Numbering::Foreign;
            self.presents = VecDeque::new();
            return Answer::Foreign;
        }
        if let Some(chain) = &mut self.chain
            && let Some(place) = place_of(completion.serial, chain.made())
        {
            chain.on_present_finished(place);
        }
        if completion.serial == FIRST {
            let before = std::mem::replace(&mut self.numbering, Numbering::PerChain);
            // Of the chain whose present passed it, unless the window has kept a
            // first present since that is taken now: that one is of the next.
            if let Numbering::FirstPassed { by, .. } = before
                && (!completion.taken || position.is_none())
            {
                return by;
            }
        }
        let Some(position) = position else {
            return Answer::Nothing;
        };
        if !completion.taken {
            self.presents.remove(position);
            return Answer::Nothing;
        }
        let present = self
            .presents
            .drain(..=position)
            .next_back()
            .expect("BUG: a present found in the queue is drained from it");
        let answer = Answer::Taken {
            present: present.count,
            frame: present
                .frame
                .filter(|_| completion.mapped)
                .map(|frame| ShownFrame {
                    frame,
                    at: completion.ust.min(now).max(present.handed_over),
                }),
        };
        let passes = match self.numbering {
            Numbering::Unknown => 0,
            Numbering::FirstPassed { passes, .. } => passes,
            Numbering::PerChain | Numbering::Foreign => return answer,
        };
        self.numbering = Numbering::FirstPassed {
            by: answer,
            passes: passes + 1,
        };
        Answer::Nothing
    }

    /// The newest present the server has not completed, where it will tell when
    /// it does: a completion has shown that the driver counts as the window
    /// does.
    pub(crate) fn on_its_way(&self) -> Option<PresentCount> {
        let newest = self.presents.back()?;
        (self.numbering == Numbering::PerChain).then_some(newest.count)
    }

    /// The first present the server has not completed that shows `frame` or a later one of
    /// the window, where it will tell when it does.
    pub(crate) fn that_shows(&self, frame: FrameStamp) -> Option<PresentCount> {
        let is_it = |shown| shows(shown, frame);
        let present = (self.presents.iter()).find(|present| present.frame.is_some_and(is_it))?;
        (self.numbering == Numbering::PerChain).then_some(present.count)
    }

    /// Whether `completion`, of a present the window keeps (`kept`) or not, can be of
    /// a driver that counts the presents of each swap chain from 1. The window's
    /// first present then completes before more than [`PASSES_KEPT`] others are
    /// taken, and no number is higher than those its presents had.
    fn may_be_of_a_chain(&self, completion: Completion, kept: bool) -> bool {
        let of_the_window = kept || completion.serial <= self.highest;
        let first = completion.serial == FIRST;
        match self.numbering {
            Numbering::Foreign => false,
            Numbering::Unknown => kept || (first && of_the_window),
            Numbering::FirstPassed { passes, .. } => {
                of_the_window && (first || !completion.taken || passes < PASSES_KEPT)
            }
            Numbering::PerChain => of_the_window,
        }
    }

    /// Whether the driver may number its presents as the window counts them:
    /// not once a completion showed it does not.
    pub(crate) fn may_name_frames(&self) -> bool {
        self.numbering != Numbering::Foreign
    }
}

/// Whether a present of `shown` puts on the screen what `frame` drew: it is that frame or a
/// later one of its window.
pub(crate) fn shows(shown: FrameStamp, frame: FrameStamp) -> bool {
    shown.address == frame.address && shown.epoch >= frame.epoch
}

/// The driver's number of a swap chain's first present.
const FIRST: u32 = 1;

/// The driver's number of the present in `place` of its swap chain, from 1: the
/// low half of the count, as the protocol's 32-bit serial carries it.
fn serial_of(place: u64) -> u32 {
    u32::try_from(place & u64::from(u32::MAX)).expect("BUG: a number masked to 32 bits fits a u32")
}

/// The place of the present of number `serial` in a swap chain that made `made`, from 1.
/// The chain's newest present of that number is the one it is taken for: a late completion
/// of a chain before it, which counted alike, then gives room early, for one frame that
/// waits in the driver, where the reverse would hold a frame back for a completion that
/// never comes.
fn place_of(serial: u32, made: u64) -> Option<u64> {
    let ahead = serial_of(made).wrapping_sub(serial);
    made.checked_sub(u64::from(ahead))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::owner::frame_lead::ChainState::{self, Unawaited};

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

    /// What the renderer's swap chain holds, with none on its way to it.
    fn chain_state(presents: &PresentsInFlight) -> ChainState {
        presents.chain().map_or(Unawaited, |chain| chain.state(0))
    }

    /// A chain that has `room` for one present more than the `presents` in it.
    const fn holds(presents: u32, room: bool) -> ChainState {
        ChainState::Holds { presents, room }
    }

    /// Present `serial` taken at the refresh that began at `ust` ms.
    const fn taken(serial: u32, ust: u64) -> Completion {
        Completion {
            serial,
            taken: true,
            mapped: true,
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

    /// Frame `epoch`, shown at `at` ms.
    fn shows(epoch: u64, at: u64) -> ShownFrame {
        ShownFrame {
            frame: frame(epoch),
            at: ms(at),
        }
    }

    /// The frame a completion heard at `now` says the window holds.
    fn shown(
        presents: &mut PresentsInFlight,
        completion: Completion,
        now: Duration,
    ) -> Option<ShownFrame> {
        match presents.completed(completion, now) {
            Answer::Taken { frame, .. } => frame,
            Answer::Nothing | Answer::Foreign => None,
        }
    }

    /// A swap chain takes as many presents as it holds, and one more for each the
    /// server completes, shown or skipped; it is empty once each of them completed.
    /// A driver that has completed none yet,
    /// and one that numbers its presents its own way, hold no frame back. The
    /// first two may complete in either order.
    #[test]
    fn a_chain_has_room_until_it_holds_its_presents() {
        let mut presents = PresentsInFlight::default();
        presents.swap_chain(Some(FrameLatency::Balanced));
        for made in 0..3 {
            presents.presenting(made, Some(frame(made)), ms(made));
            assert_eq!(
                chain_state(&presents),
                Unawaited,
                "nothing is known of the driver yet"
            );
        }
        let _ = presents.completed(taken(1, 16), ms(17));
        assert_eq!(chain_state(&presents), holds(2, false), "two wait");
        let _ = presents.completed(skipped(2, 33), ms(34));
        assert_eq!(chain_state(&presents), holds(1, true), "one waits");
        let _ = presents.completed(taken(3, 50), ms(51));
        assert_eq!(chain_state(&presents), holds(0, true), "none waits");

        let mut swapped = PresentsInFlight::default();
        swapped.swap_chain(Some(FrameLatency::Low));
        for made in 0..2 {
            swapped.presenting(made, Some(frame(made)), ms(made));
        }
        let _ = swapped.completed(taken(2, 16), ms(17));
        let _ = swapped.completed(skipped(1, 16), ms(17));
        assert_eq!(chain_state(&swapped), holds(0, true), "none waits");
        swapped.presenting(2, Some(frame(3)), ms(18));
        assert_eq!(chain_state(&swapped), holds(1, false), "one waits");

        let mut foreign = PresentsInFlight::default();
        foreign.swap_chain(Some(FrameLatency::Low));
        foreign.presenting(0, Some(frame(1)), ms(0));
        let _ = foreign.completed(taken(7, 16), ms(17));
        foreign.presenting(1, Some(frame(2)), ms(18));
        assert_eq!(chain_state(&foreign), Unawaited);
    }

    /// What a chain before it left in flight takes no room of the next one, which
    /// counts from none: neither presents the server never completes, though they
    /// have the numbers of its own, nor one completed late. With no chain, nothing
    /// is waited for.
    /// Red-check: count every present the server has not completed, and the lost
    /// one keeps the room of the next chain's first.
    /// ```diff
    /// src/window/linux/x11/presented.rs
    /// -(self.chain).filter(|_| self.numbering == Numbering::PerChain)
    /// +(self.chain).filter(|_| self.numbering == Numbering::PerChain).map(|_| {
    /// +    let mut all = ChainPresents::new(FrameLatency::Low);
    /// +    all.on_present_started(self.presents.len() as u64);
    /// +    all
    /// +})
    /// ```
    #[test]
    fn a_chain_has_the_room_of_its_own_presents() {
        let mut presents = PresentsInFlight::default();
        presents.swap_chain(Some(FrameLatency::Low));
        presents.presenting(0, Some(frame(1)), ms(0));
        let _ = presents.completed(taken(1, 16), ms(17));
        presents.presenting(1, Some(frame(2)), ms(18));
        assert_eq!(chain_state(&presents), holds(1, false));
        presents.swap_chain(None);
        assert_eq!(chain_state(&presents), Unawaited, "no chain");

        // The second present of the first chain is lost.
        presents.swap_chain(Some(FrameLatency::Low));
        assert_eq!(chain_state(&presents), holds(0, true), "it made none");
        presents.presenting(0, Some(frame(3)), ms(20));
        assert_eq!(chain_state(&presents), holds(1, false));
        let _ = presents.completed(taken(1, 33), ms(34));
        assert_eq!(chain_state(&presents), holds(0, true));
        presents.presenting(1, Some(frame(4)), ms(35));
        assert_eq!(chain_state(&presents), holds(1, false));
        let _ = presents.completed(taken(2, 50), ms(51));
        assert_eq!(
            chain_state(&presents),
            holds(0, true),
            "its own second present is shown"
        );

        // A present of a chain before it, with a number it has not reached.
        presents.swap_chain(Some(FrameLatency::Low));
        presents.presenting(0, Some(frame(5)), ms(52));
        let _ = presents.completed(taken(2, 66), ms(67));
        assert_eq!(chain_state(&presents), holds(1, false));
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

        for (completion, frame, why) in [
            (taken(1, 1016), Some(shows(10, 1016)), "the first"),
            (skipped(2, 1033), None, "skipped"),
            (
                taken(3, 1033),
                Some(shows(12, 1033)),
                "the one that replaced it",
            ),
            (taken(3, 1050), None, "a repeat"),
            (taken(4, 1050), None, "no frame of the window"),
            (taken(5, 1066), Some(shows(14, 1066)), "the last"),
        ] {
            let now = completion.ust + ms(1);
            assert_eq!(shown(&mut presents, completion, now), frame, "{why}");
        }
    }

    /// The refresh a completion names is known until the next present is taken; a
    /// skipped one names none. One heard of before the moment it names began by then.
    /// Red-check: keep a moment to come, and on a display whose blank is a tenth of its
    /// refresh every frame counts as late.
    /// ```diff
    /// src/window/linux/x11/presented.rs
    /// -self.refreshed = Some(completion.ust.min(now));
    /// +self.refreshed = Some(completion.ust);
    /// ```
    #[test]
    fn the_newest_refresh_is_the_last_present_takens() {
        let mut presents = PresentsInFlight::default();
        assert_eq!(presents.refreshed(), None);
        for (completion, now, refreshed) in [
            (taken(1, 1016), 1017, 1016),
            (skipped(2, 1030), 1031, 1016),
            (taken(3, 1033), 1040, 1033),
            (taken(4, 1050), 1049, 1049),
        ] {
            let _ = presents.completed(completion, ms(now));
            assert_eq!(presents.refreshed(), Some(ms(refreshed)), "{completion:?}");
        }
    }

    /// The server completes a present another replaced before the older one on
    /// its way to the screen, or after the one that replaced it: each still
    /// names its own frame, the window's first present included. The last frame
    /// shown before the first present told that the numbers are the chain's is
    /// named as it tells, skipped or taken, and never after a later one: a swap
    /// chain's first that is taken in between says that the lost one's is over.
    ///
    /// Red-check: take a completion of another present before the first for a
    /// driver's own number; keep the passing frame when a first is taken.
    /// ```diff
    /// src/window/linux/x11/presented.rs
    /// -Numbering::Unknown => kept || (first && of_the_window),
    /// +Numbering::Unknown => first && of_the_window,
    /// ```
    /// ```diff
    /// src/window/linux/x11/presented.rs
    /// -if let Numbering::FirstPassed { by, .. } = before
    /// -    && (!completion.taken || position.is_none())
    /// -{
    /// +if let Numbering::FirstPassed { by, .. } = before {
    /// ```
    #[test]
    fn a_skipped_present_ends_itself_alone() {
        let orders: [&[(Completion, Option<ShownFrame>)]; 5] = [
            &[
                (skipped(2, 1003), None),
                (taken(1, 1016), Some(shows(10, 1016))),
                (taken(3, 1033), Some(shows(12, 1033))),
            ],
            &[
                (taken(2, 1016), None),
                (skipped(1, 1016), Some(shows(11, 1016))),
                (taken(3, 1033), Some(shows(12, 1033))),
            ],
            &[
                (taken(1, 1016), Some(shows(10, 1016))),
                (taken(3, 1033), Some(shows(12, 1033))),
                (skipped(2, 1033), None),
            ],
            // The first was made before the window was on a screen, and waits
            // for the server's clock of one tick a second.
            &[
                (taken(2, 1016), None),
                (taken(1, 1030), Some(shows(11, 1016))),
                (taken(3, 1033), Some(shows(12, 1033))),
            ],
            &[
                (taken(2, 1016), None),
                (taken(3, 1033), None),
                (taken(1, 1034), Some(shows(12, 1033))),
            ],
        ];
        for order in orders {
            let mut presents = PresentsInFlight::default();
            for made in 0..3 {
                presents.presenting(made, Some(frame(10 + made)), ms(1000 + made));
            }
            for &(completion, frame) in order {
                let answer = shown(&mut presents, completion, ms(1034));
                assert_eq!(answer, frame, "{completion:?} of {order:?}");
            }
            assert!(presents.may_name_frames(), "{order:?}");
        }

        // The first present of the first chain is lost, and that of the next is
        // taken.
        let mut presents = PresentsInFlight::default();
        for (made, epoch) in [(0, 10), (1, 11), (0, 20), (1, 21), (2, 22)] {
            presents.presenting(made, Some(frame(epoch)), ms(1000));
        }
        for (completion, frame) in [
            (taken(2, 1016), None),
            (taken(1, 1033), Some(shows(20, 1033))),
            (skipped(2, 1050), None),
            (taken(3, 1050), Some(shows(22, 1050))),
        ] {
            let answer = shown(&mut presents, completion, ms(1051));
            assert_eq!(answer, frame, "{completion:?}");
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
            shown(&mut presents, taken(1, 1016), ms(1017)),
            Some(shows(10, 1016))
        );
        for made in 0..3 {
            presents.presenting(made, Some(frame(20 + made)), ms(1018));
        }
        for (serial, epoch) in [(2, 11), (3, 12), (1, 20), (2, 21), (3, 22)] {
            assert_eq!(
                shown(&mut presents, taken(serial, 1033), ms(1034)),
                Some(shows(epoch, 1033))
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
                shown(&mut presents, taken(serial, 1016), ms(1017)),
                Some(shows(epoch, 1016))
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
            ("its first is past the window's", &[0], &[], taken(2, 1016)),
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
                let _ = presents.completed(completion, ms(1017));
            }
            assert!(presents.may_name_frames(), "{driver}: not known yet");
            assert_eq!(
                presents.completed(gives_away, ms(1034)),
                Answer::Foreign,
                "{driver}"
            );
            assert!(!presents.may_name_frames(), "{driver}");
            presents.presenting(1, Some(frame(9)), ms(1035));
            assert_eq!(presents.on_its_way(), None, "{driver}");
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

    /// A driver that counts from the second present on names the window's own,
    /// one off: it is found out as the first one's number never comes. The
    /// window names no frame until then.
    #[test]
    fn a_driver_whose_first_number_never_comes_reports_nothing() {
        let mut presents = PresentsInFlight::default();
        presents.presenting(0, Some(frame(0)), ms(1000));
        for passed in 1..=u64::try_from(PASSES_KEPT).expect("a small number") {
            presents.presenting(passed, Some(frame(passed)), ms(1000 + passed));
            let serial = serial_of(passed + 1);
            assert_eq!(
                presents.completed(taken(serial, 1000 + passed), ms(1000 + passed)),
                Answer::Nothing
            );
        }
        assert!(presents.may_name_frames(), "the first may tell yet");
        let next = u64::try_from(PASSES_KEPT).expect("a small number") + 1;
        presents.presenting(next, Some(frame(next)), ms(2000));
        assert_eq!(
            presents.completed(taken(serial_of(next + 1), 2000), ms(2000)),
            Answer::Foreign
        );
    }

    /// A frame taken for a window that is not on the screen is shown by nobody,
    /// though the window is mapped by the time its number tells.
    #[test]
    fn a_frame_of_an_unmapped_window_is_not_shown() {
        let unseen = |serial, ust| Completion {
            mapped: false,
            ..taken(serial, ust)
        };
        let mut presents = PresentsInFlight::default();
        for made in 0..4 {
            presents.presenting(made, Some(frame(10 + made)), ms(1000));
        }
        for (completion, frame) in [
            (unseen(2, 1016), None),
            (skipped(1, 1017), None),
            (unseen(3, 1033), None),
            (taken(4, 1050), Some(shows(13, 1050))),
        ] {
            let answer = shown(&mut presents, completion, ms(1051));
            assert_eq!(answer, frame, "{completion:?}");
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
                shown(&mut presents, taken(1, ust), ms(2020)),
                Some(shows(1, at)),
                "stamped {ust}"
            );
        }
    }

    /// A present can be waited for once a completion has shown that the driver
    /// counts as the window does, and until the server completes it: the counts
    /// go on from one swap chain to the next, and a completion names the last
    /// present that is done with, whether it carried a frame of the window or
    /// not. A skipped one names none: the present that replaced it is still to
    /// come.
    #[test]
    fn a_present_is_waited_for_by_its_count() {
        let taken_of = |presents: &mut PresentsInFlight, completion| match presents
            .completed(completion, ms(1050))
        {
            Answer::Taken { present, .. } => Some(present),
            Answer::Nothing | Answer::Foreign => None,
        };
        let mut presents = PresentsInFlight::default();
        presents.presenting(0, None, ms(1000));
        assert_eq!(presents.on_its_way(), None, "nothing completed yet");
        let first = Some(PresentCount(1));
        assert_eq!(taken_of(&mut presents, taken(1, 1016)), first);
        assert_eq!(presents.on_its_way(), None, "it made none since");

        // Two of a new swap chain: the second replaces the first.
        presents.presenting(0, Some(frame(1)), ms(1020));
        presents.presenting(1, Some(frame(2)), ms(1021));
        let last = Some(PresentCount(3));
        assert_eq!(presents.on_its_way(), last);
        assert_eq!(taken_of(&mut presents, skipped(1, 1033)), None);
        assert_eq!(presents.on_its_way(), last);
        assert_eq!(taken_of(&mut presents, taken(2, 1033)), last);
        assert_eq!(presents.on_its_way(), None);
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
        assert_eq!(serial_of(1), FIRST);
        assert_eq!(serial_of(u64::from(u32::MAX)), u32::MAX);
        assert_eq!(serial_of(u64::from(u32::MAX) + 1), 0);
        assert_eq!(serial_of(u64::from(u32::MAX) + 2), 1);
    }
}
