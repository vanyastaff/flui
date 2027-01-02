//! Apple's player: an `AVQueuePlayer`, whose picture is an `AVPlayerLayer` in the window's view.
//!
//! The player tells what changed, mostly on the main thread and in the middle of a call of ours. So
//! a letter is put into the mail for each, and at a turn of the owner's the player is read as it is
//! then (`hearing`).

#![expect(
    unsafe_code,
    reason = "AVFoundation is reached through Objective-C messages, each on the main thread"
)]

use std::cell::{Cell, RefCell};
use std::fmt;
use std::rc::{Rc, Weak};
use std::time::Duration;

use block2::RcBlock;
use flui_foundation::geometry::Size;
use flui_foundation::panic::{AfterPanic, os_entry};
use flui_platform::capability::CompletionSource;
use flui_platform::video::{
    EngineClock, EngineVideo, Length, PicturePlace, SeekId, SeekTo, Stop, VideoEnd, VideoEngine,
    VideoFacts, VideoFailure, VideoFailureKind, VideoOrder, VideoSource,
};
use flui_platform::{EngineValue, Unsupported};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::Bool;
#[cfg(target_os = "macos")]
use objc2_app_kit::NSView as View;
use objc2_av_foundation::{
    AVLayerVideoGravityResize, AVMediaTypeVideo, AVPlayerActionAtItemEnd, AVPlayerItem,
    AVPlayerItemStatus, AVPlayerItemTrack, AVPlayerLayer, AVPlayerStatus,
    AVPlayerTimeControlStatus, AVQueuePlayer, AVURLAsset, NSValueAVFoundationExtensions as _,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_media::{CMTime, CMTimeFlags};
use objc2_foundation::{NSString, NSURL};
use objc2_quartz_core::CATransaction;
#[cfg(target_os = "ios")]
use objc2_ui_kit::UIView as View;

use crate::mail::Mail;
use failure::failure;
use hearing::{Event, Hearing};

mod failure;
mod hearing;
#[cfg(target_os = "ios")]
mod sound;

/// How near the length the clock is where the film ended, in seconds.
const NEAR: f64 = 0.1;

/// Videos in players of `AVFoundation`'s.
#[derive(Debug)]
pub(crate) struct Players {
    main: MainThreadMarker,
    turns: CompletionSource,
    #[cfg(target_os = "ios")]
    sound: Rc<sound::Sound>,
}

impl Players {
    /// `turns` wakes the owner, whose thread is the main one.
    pub(crate) fn new(main: MainThreadMarker, turns: &CompletionSource) -> Self {
        Self {
            main,
            turns: turns.clone(),
            #[cfg(target_os = "ios")]
            sound: Rc::default(),
        }
    }
}

impl VideoEngine for Players {
    fn open(
        &self,
        end: VideoEnd,
        source: &VideoSource,
        order: &VideoOrder,
        from: Duration,
    ) -> Result<Box<dyn EngineVideo>, Unsupported> {
        let Some(address) = address(source) else {
            end.failed(VideoFailure::new(
                VideoFailureKind::NotFound,
                "the system has no address for the source",
            ));
            return Ok(Box::new(Player(None)));
        };
        let film = Film::new(self, end, &address, order, from);
        film.hears();
        Ok(Box::new(Player(Some(film))))
    }
}

fn address(source: &VideoSource) -> Option<Retained<NSURL>> {
    match source {
        VideoSource::Address(address) => {
            NSURL::URLWithString(&NSString::from_str(address.as_str()))
        }
        VideoSource::File(path) => {
            let path = NSString::from_str(path.to_str()?);
            Some(NSURL::fileURLWithPath(&path))
        }
        _ => None,
    }
}

/// A film, which goes with this. None where it has no address.
struct Player(Option<Rc<Film>>);

struct Film {
    main: MainThreadMarker,
    player: Retained<AVQueuePlayer>,
    layer: Retained<AVPlayerLayer>,
    asset: Retained<AVURLAsset>,
    hearing: Retained<Hearing>,
    end: VideoEnd,
    order: Cell<VideoOrder>,
    /// Where the film is to begin, until the player was sent there: it seeks in no film it does not
    /// know yet.
    begins_at: Cell<Option<Duration>>,
    /// The film stands where it begins, and does as it is ordered from then on.
    has_begun: Cell<bool>,
    /// The seek the player has not answered.
    seek: Cell<Option<SeekId>>,
    /// The player said so, and no seek led away since.
    has_ended: Cell<bool>,
    /// In a place of the window's, or in none.
    is_placed: Cell<bool>,
    mail: Mail<Event>,
    turns: CompletionSource,
    /// The item that plays, as far as the owner has heard.
    plays: RefCell<Option<Retained<AVPlayerItem>>>,
    /// The item that was lined up last, for a film that goes round.
    next: RefCell<Option<Retained<AVPlayerItem>>>,
    #[cfg(target_os = "ios")]
    sound: sound::Wish,
}

impl Film {
    fn new(
        players: &Players,
        end: VideoEnd,
        address: &NSURL,
        order: &VideoOrder,
        from: Duration,
    ) -> Rc<Self> {
        let main = players.main;
        let mail = Mail::default();
        let hearing = Hearing::new(mail.clone());
        // SAFETY: calls on objects of the main thread, with no options that could be of a wrong
        // kind.
        let film = unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(address, None);
            let player = AVQueuePlayer::new(main);
            player.setActionAtItemEnd(AVPlayerActionAtItemEnd::Pause);
            // The picture stays in the interface, and the interface says when the display stays lit.
            player.setAllowsExternalPlayback(false);
            player.setPreventsDisplaySleepDuringVideoPlayback(false);
            let layer = AVPlayerLayer::playerLayerWithPlayer(Some(&player));
            if let Some(whole) = AVLayerVideoGravityResize {
                layer.setVideoGravity(whole);
            }
            Self {
                main,
                player,
                layer,
                asset,
                hearing,
                end,
                order: Cell::new(*order),
                begins_at: Cell::new((!from.is_zero()).then_some(from)),
                has_begun: Cell::new(false),
                seek: Cell::new(None),
                has_ended: Cell::new(false),
                is_placed: Cell::new(false),
                mail,
                turns: players.turns.clone(),
                plays: RefCell::default(),
                next: RefCell::default(),
                #[cfg(target_os = "ios")]
                sound: sound::Wish::new(&players.sound),
            }
        };
        film.hearing.hear(&film.player, &film.layer);
        #[cfg(target_os = "ios")]
        sound::hear(&film.hearing, &film.player);
        film.line_up();
        Rc::new(film)
    }

    /// Reads the mail at the owner's turns, as long as the film is there.
    fn hears(self: &Rc<Self>) {
        let film = Rc::downgrade(self);
        self.mail.wait(&self.turns, move |events| {
            let Some(film) = Weak::upgrade(&film) else {
                return;
            };
            film.hears();
            for event in events {
                film.did(event);
            }
        });
    }

    /// Puts the film behind the item that plays, or as the first one.
    fn line_up(&self) {
        // SAFETY: calls on objects of the main thread. An item is made for this queue and is in no
        // other, so it can be put there.
        let item = unsafe {
            let item = AVPlayerItem::playerItemWithAsset(&self.asset, self.main);
            self.hearing.hear_item(&item);
            self.player.insertItem_afterItem(&item, None);
            item
        };
        self.next.replace(Some(item));
    }

    /// A film that goes round has itself lined up behind it, which the player goes on to without a
    /// gap. One without an end never gets there.
    fn queue_repeat(&self) {
        let Some(item) = self.item() else { return };
        let is_last = (self.next.borrow().as_ref()).is_some_and(|next| *next == item);
        let is_whole = self.length().is_some_and(|length| length > 0.0);
        if !(self.order.get().goes_round && is_last && is_whole) {
            return;
        }
        self.line_up();
        // SAFETY: a call on an object of the main thread.
        unsafe { (self.player).setActionAtItemEnd(AVPlayerActionAtItemEnd::Advance) };
    }

    fn item(&self) -> Option<Retained<AVPlayerItem>> {
        // SAFETY: a getter of an object of the main thread.
        unsafe { self.player.currentItem() }
    }

    /// In seconds; nothing while it is not known, and for what has no end.
    fn length(&self) -> Option<f64> {
        // SAFETY: a getter of an object of the main thread.
        seconds(unsafe { self.item()?.duration() })
    }

    fn control(&self) -> AVPlayerTimeControlStatus {
        // SAFETY: a getter of an object of the main thread.
        unsafe { self.player.timeControlStatus() }
    }

    /// The system's own `did play to the end` comes some time after the clock is there, and not for
    /// a film that was sent there as it stood.
    fn is_at_its_end(&self) -> bool {
        self.has_ended.get() || self.is_near_its_end(0.006)
    }

    /// Not while it is on its way elsewhere: its clock is still at the end then.
    fn is_near_its_end(&self, seconds: f64) -> bool {
        let is_there = || Some(self.at()? >= self.length()? - seconds);
        !self.order.get().goes_round && self.seek.get().is_none() && is_there().unwrap_or(false)
    }

    /// Tells that the film is at its end, where the player is there.
    fn report_end(&self) {
        if self.is_at_its_end() {
            let order = self.order.get().id;
            self.end.stopped(order, Stop::Ended, self.clock());
        }
    }

    fn at(&self) -> Option<f64> {
        // SAFETY: a getter of an object of the main thread.
        seconds(unsafe { self.player.currentTime() })
    }

    fn clock(&self) -> EngineClock {
        let is_at_its_end = self.is_at_its_end();
        let (at, length) = (self.at().unwrap_or_default(), self.length());
        let at = match length {
            Some(length) if is_at_its_end => length,
            Some(length) => at.min(length),
            None => at,
        };
        let at = Duration::try_from_secs_f64(at).unwrap_or_default();
        let runs = self.control() == AVPlayerTimeControlStatus::Playing
            && !is_at_its_end
            && self.seek.get().is_none();
        if runs {
            // SAFETY: a getter of an object of the main thread.
            EngineClock::runs(at, f64::from(unsafe { self.player.rate() }))
        } else {
            EngineClock::stands(at)
        }
    }

    fn did(&self, event: Event) {
        match event {
            Event::Player => self.report_loss(),
            Event::Ready => self.on_item_status(),
            Event::Facts => {
                self.tell_facts();
                self.queue_repeat();
            }
            // It went round.
            Event::Item => {
                let item = self.item();
                let went = self.plays.replace(item.clone());
                if let Some(went) = went.filter(|went| Some(went) != item.as_ref()) {
                    self.hearing.forget_item(&went);
                }
                self.queue_repeat();
                self.report_clock();
            }
            Event::Jumped => self.report_clock(),
            Event::Picture => self.report_first_picture(),
            Event::Control => self.report_play_state(),
            // One that was sent elsewhere since is not there any more.
            Event::End if self.is_near_its_end(NEAR) => {
                self.has_ended.set(true);
                self.report_end();
            }

            Event::Broke(kind, words) => self.end.failed(VideoFailure::new(kind, words)),
            Event::Sought(None) => self.seek_to_start(),
            Event::Sought(Some(seek)) if self.seek.get() == Some(seek) => {
                self.seek.set(None);
                self.end.sought(seek, self.clock());
                self.report_end();
            }
            // An end that is a round, and a seek another one took the place of.
            Event::End | Event::Sought(Some(_)) => {}
            Event::Stopped(why) => self.stood(why),
            Event::InterruptionOver(goes_on) => self.end.interruption_over(goes_on),
            Event::Reset => {
                #[cfg(target_os = "ios")]
                self.sound.went();
                self.end.lost("the media services began anew");
            }
        }
    }

    /// Until the film is where it is to begin, its clock says nothing.
    fn report_clock(&self) {
        if self.has_begun.get() {
            self.end.course(self.clock());
        }
    }

    fn report_loss(&self) {
        // SAFETY: getters of an object of the main thread.
        let (status, error) = unsafe { (self.player.status(), self.player.error()) };
        if status == AVPlayerStatus::Failed {
            self.end.lost(&failure(error.as_deref()).words);
        }
    }

    fn on_item_status(&self) {
        let Some(item) = self.item() else { return };
        // SAFETY: getters of an object of the main thread.
        match unsafe { item.status() } {
            AVPlayerItemStatus::ReadyToPlay => {
                self.tell_facts();
                self.queue_repeat();
                if !self.has_begun.get() {
                    self.seek_to_start();
                }
            }
            AVPlayerItemStatus::Failed => {
                // SAFETY: as above.
                self.end.failed(failure(unsafe { item.error() }.as_deref()));
            }
            _ => {}
        }
    }

    /// Sends the film where it begins, and once it is there has it do as it is ordered. No picture
    /// from before that place is shown for the first one.
    fn seek_to_start(&self) {
        if let Some(place) = self.begins_at.take() {
            self.go(None, place, SeekTo::Exact);
            return;
        }
        self.has_begun.set(true);
        self.apply_order();
        self.report_first_picture();
        self.report_end();
    }

    /// Tells the first picture. A sound alone has none, and the layer of a film that nobody shows
    /// makes none: such a one is there as it plays.
    fn report_first_picture(&self) {
        // SAFETY: a getter of an object of the main thread.
        let has_one = unsafe { self.layer.isReadyForDisplay() };
        let plays_unseen =
            || !self.is_placed.get() && self.control() == AVPlayerTimeControlStatus::Playing;
        if self.has_begun.get() && (has_one || plays_unseen() || self.is_sound_alone()) {
            self.end.ready();
        }
    }

    /// What the film has is known, and no picture is among it. A stream may name its sound a moment
    /// before its picture: then it is said to be ready that moment early.
    fn is_sound_alone(&self) -> bool {
        let Some(item) = self.item() else {
            return false;
        };
        // SAFETY: getters of objects of the main thread, and a constant of the framework's.
        unsafe {
            let is_no_picture = |track: Retained<AVPlayerItemTrack>| {
                let kind = track.assetTrack().map(|track| track.mediaType());
                kind.zip(AVMediaTypeVideo)
                    .is_some_and(|(kind, video)| !kind.isEqualToString(video))
            };
            let tracks = item.tracks();
            !tracks.is_empty() && tracks.iter().all(is_no_picture)
        }
    }

    /// The player went on, waits or stopped.
    fn report_play_state(&self) {
        let order = self.order.get();
        match self.control() {
            AVPlayerTimeControlStatus::Playing => {
                self.end.running(order.id, self.clock());
                self.report_first_picture();
            }
            AVPlayerTimeControlStatus::WaitingToPlayAtSpecifiedRate => {
                self.end.stopped(order.id, Stop::Waiting, self.clock());
            }
            // A phone says why, by another way.
            _ if cfg!(target_os = "ios") => {}
            _ => self.stood(Stop::BySystem),
        }
    }

    /// The player stands: for `why`, where we did not ask it to. It stands by itself until the film
    /// begins, and says so as it takes the film: nobody stopped it then.
    fn stood(&self, why: Stop) {
        let was_stopped =
            self.has_begun.get() && self.control() == AVPlayerTimeControlStatus::Paused;
        if !was_stopped && why != Stop::Interrupted {
            return;
        }
        let order = self.order.get();
        // It stands there some time before it says that it ended.
        if order.plays && self.is_near_its_end(NEAR) {
            self.has_ended.set(true);
        }
        if self.is_at_its_end() {
            self.report_end();
        } else {
            let is_ours = !order.plays && why == Stop::BySystem;
            let why = if is_ours { Stop::Asked } else { why };
            self.end.stopped(order.id, why, self.clock());
        }
    }

    fn tell_facts(&self) {
        let Some(item) = self.item() else { return };
        // SAFETY: getters of an object of the main thread.
        let (is_ready, length, size) = unsafe {
            (
                item.status() == AVPlayerItemStatus::ReadyToPlay,
                item.duration(),
                item.presentationSize(),
            )
        };
        if !is_ready {
            return;
        }
        let mut facts = VideoFacts::new();
        facts.length = if length.flags.contains(CMTimeFlags::Indefinite) {
            EngineValue::Is(Length::Live)
        } else {
            let whole = seconds(length).and_then(|whole| Duration::try_from_secs_f64(whole).ok());
            whole.map_or(EngineValue::NotYet, |whole| {
                EngineValue::Is(Length::Whole(whole))
            })
        };
        facts.size = EngineValue::Is(Size::new(size.width, size.height));
        facts.buffered = self
            .buffered(&item)
            .map_or(EngineValue::NotYet, EngineValue::Is);
        facts.has_volume = EngineValue::Is(true);
        self.end.facts(facts);
    }

    /// The end of what there is without a gap from where the film is.
    fn buffered(&self, item: &AVPlayerItem) -> Option<Duration> {
        let at = self.at()?;
        // SAFETY: getters of an object of the main thread, whose values are all time ranges.
        let ranges = unsafe { item.loadedTimeRanges() };
        let around = ranges.iter().find_map(|range| {
            // SAFETY: as above.
            let range = unsafe { range.CMTimeRangeValue() };
            let start = seconds(range.start)?;
            let end = start + seconds(range.duration)?;
            (start <= at + 0.1 && at <= end).then_some(end)
        });
        Duration::try_from_secs_f64(around?).ok()
    }

    /// Has the player do as the order says.
    fn apply_order(&self) {
        if !self.has_begun.get() {
            return;
        }
        let order = self.order.get();
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the player takes a small float"
        )]
        let (volume, speed) = (order.volume.get() as f32, order.speed.get() as f32);
        #[cfg(target_os = "ios")]
        if order.plays {
            self.sound.set_heard(Some(order.mixing));
        }
        // SAFETY: calls on an object of the main thread, with plain values.
        unsafe {
            self.player.setMuted(order.is_muted);
            self.player.setVolume(volume);
            if !order.plays {
                self.player.pause();
                #[cfg(target_os = "ios")]
                self.sound.set_heard(None);
            } else if self.is_at_its_end() {
                // A start there is one from the beginning, which the contract asks for as a seek.
                self.report_end();
            } else if self.player.rate().to_bits() != speed.to_bits() {
                self.player.setRate(speed);
            }
        }
    }

    /// Sends the player to `place`; it answers with a letter that names `seek`, also where another
    /// one takes its place.
    fn go(&self, seek: Option<SeekId>, place: Duration, how: SeekTo) {
        self.has_ended.set(false);
        self.seek.set(seek);
        let mail = self.mail.clone();
        let done = RcBlock::new(move |_: Bool| {
            os_entry("seekToTime:", (), AfterPanic::Answer(|()| ()), || {
                mail.put(Event::Sought(seek));
            });
        });
        // SAFETY: a constant of the framework's, and a call on an object of the main thread. The
        // block holds the mail alone, which is shared between threads.
        unsafe {
            let tolerance = match how {
                SeekTo::Near => objc2_core_media::kCMTimePositiveInfinity,
                SeekTo::Exact => time(Duration::ZERO),
            };
            self.player
                .seekToTime_toleranceBefore_toleranceAfter_completionHandler(
                    time(place),
                    tolerance,
                    tolerance,
                    &done,
                );
        }
    }

    /// Fills `size` logical pixels of the view the layer is in, at once.
    fn resize_layer(&self, size: Size<f64>) {
        // Core Animation ends the application for a size that is no number.
        if !(size.width.is_finite() && size.height.is_finite()) {
            return;
        }
        CATransaction::begin();
        CATransaction::setDisableActions(true);
        self.layer.setFrame(CGRect::new(
            CGPoint::ZERO,
            CGSize::new(size.width, size.height),
        ));
        CATransaction::commit();
    }
}

/// A place of the film as the player takes it, to the nanosecond.
fn time(place: Duration) -> CMTime {
    CMTime {
        value: i64::try_from(place.as_nanos()).unwrap_or(i64::MAX),
        timescale: 1_000_000_000,
        flags: CMTimeFlags::Valid,
        epoch: 0,
    }
}

/// The seconds of a time that is a number.
fn seconds(time: CMTime) -> Option<f64> {
    // SAFETY: a function of a value.
    let seconds = unsafe { time.seconds() };
    seconds.is_finite().then_some(seconds)
}

impl EngineVideo for Player {
    fn order(&self, order: &VideoOrder) {
        let Some(film) = &self.0 else { return };
        film.order.set(*order);
        let before = film.control();
        film.apply_order();
        let now = film.control();
        // Where the player does already what is asked, nothing changes and nobody says so.
        if before != now || film.is_at_its_end() {
            return;
        }
        let clock = film.clock();
        match now {
            AVPlayerTimeControlStatus::Playing if order.plays => film.end.running(order.id, clock),
            AVPlayerTimeControlStatus::Paused if order.plays => {}
            AVPlayerTimeControlStatus::Paused => {
                film.end.stopped(order.id, Stop::Asked, clock);
            }
            _ => film.end.stopped(order.id, Stop::Waiting, clock),
        }
    }

    fn seek(&self, seek: SeekId, to: Duration, how: SeekTo) {
        let Some(film) = &self.0 else { return };
        if !film.has_begun.get() {
            film.begins_at.set(Some(to));
            film.end.sought(seek, EngineClock::stands(to));
            return;
        }
        // It stands there by itself, and its own word on that is still to come.
        let had_ended = film.is_near_its_end(NEAR);
        film.go(Some(seek), to, how);
        if had_ended && film.order.get().plays {
            film.apply_order();
        }
    }

    fn look(&self) {
        if let Some(film) = &self.0 {
            film.report_clock();
        }
    }

    fn place(&self, place: Option<&PicturePlace>) {
        let Some(film) = &self.0 else { return };
        film.is_placed.set(false);
        film.layer.removeFromSuperlayer();
        let Some(place) = place else { return };
        let view = place.container.get::<Retained<View>>();
        #[cfg(target_os = "macos")]
        let into = view.and_then(|view| {
            view.setWantsLayer(true);
            view.layer()
        });
        #[cfg(target_os = "ios")]
        let into = view.map(|view| view.layer());
        let Some(into) = into else {
            film.end.lost("the window has no place for the picture");
            return;
        };
        film.resize_layer(place.size);
        into.addSublayer(&film.layer);
        film.is_placed.set(true);
    }

    fn resized(&self, size: Size<f64>, _scale: f64) {
        if let Some(film) = &self.0 {
            film.resize_layer(size);
        }
    }
}

impl Drop for Film {
    fn drop(&mut self) {
        self.hearing.forget(&self.player, &self.layer);
        self.mail.close();
        // A letter may be on its way on another thread: what writes it goes a turn later.
        let hearing = self.hearing.clone();
        let (rung, bell) = self.turns.pending();
        rung.on_complete(move |_| {
            let _held = &hearing;
        });
        let _ = bell.resolve(());
        self.layer.removeFromSuperlayer();
        // SAFETY: calls on objects of the main thread. A player without items holds no decoder and
        // loads nothing.
        unsafe {
            self.player.pause();
            self.player.removeAllItems();
            self.layer.setPlayer(None);
        }
    }
}

impl fmt::Debug for Player {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Player").finish_non_exhaustive()
    }
}
