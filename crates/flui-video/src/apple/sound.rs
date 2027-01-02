//! The sound of a phone, which is the whole application's: one session says whether what it plays
//! stops the others.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::video::{AudioMixing, Stop};
use objc2::runtime::AnyObject;
use objc2::sel;
use objc2_av_foundation::{
    AVPlayerRateDidChangeNotification, AVPlayerRateDidChangeReasonAppBackgrounded,
    AVPlayerRateDidChangeReasonAudioSessionInterrupted, AVPlayerRateDidChangeReasonKey,
};
use objc2_avf_audio::{
    AVAudioSession, AVAudioSessionCategory, AVAudioSessionCategoryAmbient,
    AVAudioSessionCategoryPlayback, AVAudioSessionCategorySoloAmbient,
    AVAudioSessionInterruptionNotification, AVAudioSessionInterruptionOptionKey,
    AVAudioSessionInterruptionOptions, AVAudioSessionInterruptionType,
    AVAudioSessionInterruptionTypeKey, AVAudioSessionMediaServicesWereResetNotification,
    AVAudioSessionSetActiveOptions,
};
use objc2_foundation::{NSNotification, NSNumber, NSString};

use super::hearing::{Event, Hearing};

/// The session, and what the videos that play now want of it. It is asked for while they do, and
/// an application that chose how it is heard keeps its choice.
#[derive(Debug, Default)]
pub(super) struct Sound {
    wishes: RefCell<Vec<Rc<Cell<Option<AudioMixing>>>>>,
    /// What the session was told for them.
    is: Cell<Option<AudioMixing>>,
    /// The category it was given by this, for them.
    set: Cell<Option<AudioMixing>>,
    has_stopped_others: Cell<bool>,
}

/// What one video wants of the session, as long as it is there.
#[derive(Debug)]
pub(super) struct Wish {
    sound: Rc<Sound>,
    wish: Rc<Cell<Option<AudioMixing>>>,
}

impl Wish {
    pub(super) fn new(sound: &Rc<Sound>) -> Self {
        let wish = Rc::default();
        sound.wishes.borrow_mut().push(Rc::clone(&wish));
        Self {
            sound: Rc::clone(sound),
            wish,
        }
    }

    /// The video plays and is heard so, or does not play.
    pub(super) fn set_heard(&self, mixing: Option<AudioMixing>) {
        if self.wish.replace(mixing) != mixing {
            self.sound.update_session();
        }
    }

    /// The session is a new one, which was told nothing. The players of before are gone with the
    /// old one, and each is told so by itself: the first forgets what all of them wanted, and the
    /// others find that done, since a video may have begun in the new session by then.
    pub(super) fn went(&self) {
        let mut wishes = self.sound.wishes.borrow_mut();
        if !wishes.iter().any(|wish| Rc::ptr_eq(wish, &self.wish)) {
            return;
        }
        wishes.clear();
        self.sound.is.set(None);
        self.sound.set.set(None);
        self.sound.has_stopped_others.set(false);
    }
}

impl Drop for Wish {
    fn drop(&mut self) {
        (self.sound.wishes.borrow_mut()).retain(|wish| !Rc::ptr_eq(wish, &self.wish));
        self.sound.update_session();
    }
}

impl Sound {
    /// Has the session do what the videos want together: one that is heard alone counts for all.
    fn update_session(&self) {
        let wishes = self.wishes.borrow();
        let is_any = |mixing| wishes.iter().any(|wish| wish.get() == Some(mixing));
        let mixing = if is_any(AudioMixing::Alone) {
            Some(AudioMixing::Alone)
        } else {
            is_any(AudioMixing::Mixed).then_some(AudioMixing::Mixed)
        };
        drop(wishes);
        if self.is.replace(mixing) == mixing {
            return;
        }
        // SAFETY: calls on the application's session from the main thread, with constants of the
        // framework's. A session that refuses leaves the sound as it was, which stops no video.
        unsafe {
            let session = AVAudioSession::sharedInstance();
            // What the system gives an application that never said how it is heard.
            let Some(system) = AVAudioSessionCategorySoloAmbient else {
                return;
            };
            let now = session.category();
            let ours = self.set.take().map_or(Some(system), category);
            if ours.is_none_or(|ours| !now.isEqualToString(ours)) {
                // The application's own, and what it stopped is its own too.
                self.has_stopped_others.set(false);
                return;
            }
            self.set.set(mixing);
            if mixing.is_none() && self.has_stopped_others.take() {
                // What it stopped goes on.
                let _ = session.setActive_withOptions_error(
                    false,
                    AVAudioSessionSetActiveOptions::NotifyOthersOnDeactivation,
                );
            }
            let next = mixing.map_or(Some(system), category);
            if let Some(next) = next {
                let _ = session.setCategory_error(next);
            }
            if mixing == Some(AudioMixing::Alone) {
                self.has_stopped_others.set(true);
                let _ = session.setActive_error(true);
            }
        }
    }
}

/// How the system calls a sound that is heard so.
fn category(mixing: AudioMixing) -> Option<&'static AVAudioSessionCategory> {
    // SAFETY: constants of the framework's.
    unsafe {
        match mixing {
            AudioMixing::Alone => AVAudioSessionCategoryPlayback,
            AudioMixing::Mixed => AVAudioSessionCategoryAmbient,
        }
    }
}

/// Has `hearing` hear why `player` stops, and what becomes of the session.
pub(super) fn hear(hearing: &Hearing, player: &AnyObject) {
    // SAFETY: constants of the frameworks', and the application's session.
    unsafe {
        hearing.hear_of(
            AVPlayerRateDidChangeNotification,
            sel!(rateChanged:),
            player,
        );
        let session = AVAudioSession::sharedInstance();
        if let Some(name) = AVAudioSessionInterruptionNotification {
            hearing.hear_of(name, sel!(soundInterrupted:), &session);
        }
        if let Some(name) = AVAudioSessionMediaServicesWereResetNotification {
            hearing.hear_of(name, sel!(servicesReset:), &session);
        }
    }
}

/// Why the player stands, if it does: whatever has no reason of its own is a stop somebody asked
/// for.
pub(super) fn why_the_rate_changed(notification: &NSNotification) -> Option<Stop> {
    let told = notification.userInfo()?;
    // SAFETY: constants of the framework's.
    let (key, interrupted, backgrounded) = unsafe {
        (
            AVPlayerRateDidChangeReasonKey,
            AVPlayerRateDidChangeReasonAudioSessionInterrupted,
            AVPlayerRateDidChangeReasonAppBackgrounded,
        )
    };
    let reason = told.objectForKey(key)?.downcast::<NSString>().ok()?;
    Some(if reason.isEqualToString(interrupted) {
        Stop::Interrupted
    } else if reason.isEqualToString(backgrounded) {
        Stop::Hidden
    } else {
        Stop::BySystem
    })
}

/// What a notification of the session says of the sound.
pub(super) fn what_interrupted(notification: &NSNotification) -> Option<Event> {
    let told = notification.userInfo()?;
    let number = |key: Option<&'static NSString>| {
        let number = told.objectForKey(key?)?.downcast::<NSNumber>().ok()?;
        Some(number.as_usize())
    };
    // SAFETY: constants of the framework's.
    let (kind, options) = unsafe {
        (
            number(AVAudioSessionInterruptionTypeKey)?,
            number(AVAudioSessionInterruptionOptionKey),
        )
    };
    if kind == AVAudioSessionInterruptionType::Began.0 {
        return Some(Event::Stopped(Stop::Interrupted));
    }
    let options = AVAudioSessionInterruptionOptions(options.unwrap_or_default());
    let goes_on = options.contains(AVAudioSessionInterruptionOptions::ShouldResume);
    Some(Event::InterruptionOver(goes_on))
}
