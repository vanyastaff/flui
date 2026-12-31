//! What the player tells, from whatever thread it does.

use std::ffi::c_void;

use flui_foundation::panic::{AfterPanic, ContainedIvars, os_entry};
use flui_platform::video::{SeekId, Stop, VideoFailureKind};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, Sel};
use objc2::{AnyThread as _, DefinedClass as _, define_class, msg_send, sel};
use objc2_av_foundation::{
    AVPlayerItem, AVPlayerItemDidPlayToEndTimeNotification,
    AVPlayerItemFailedToPlayToEndTimeErrorKey, AVPlayerItemFailedToPlayToEndTimeNotification,
    AVPlayerItemTimeJumpedNotification,
};
use objc2_foundation::{
    NSError, NSKeyValueObservingOptions, NSNotification, NSNotificationCenter, NSNotificationName,
    NSObjectNSKeyValueObserverRegistration as _, NSString, ns_string,
};

use super::failure;
use crate::mail::Mail;

/// What happened. The player is read as it is once the owner hears of it.
#[derive(Clone, Debug, PartialEq)]
pub(super) enum Event {
    /// The player itself is well, or not any more.
    Player,
    /// Another item is played.
    Item,
    /// The item is ready, or failed.
    Ready,
    /// The length, the size or what is loaded.
    Facts,
    /// It plays, waits or stands.
    Control,
    /// The layer has a picture.
    Picture,
    /// The item came to its end.
    End,
    /// The clock went another way than its course.
    Jumped,
    /// The item broke off.
    Broke(VideoFailureKind, String),
    /// A seek of ours is over; the first one of a film has no number.
    Sought(Option<SeekId>),
    /// The clock stopped, for this.
    #[cfg_attr(target_os = "macos", expect(dead_code, reason = "a phone tells it"))]
    Stopped(Stop),
    /// The sound is given back, and the video is to go on or not.
    #[cfg_attr(target_os = "macos", expect(dead_code, reason = "a phone tells it"))]
    InterruptionOver(bool),
    /// Every player of the system's went.
    #[cfg_attr(target_os = "macos", expect(dead_code, reason = "a phone tells it"))]
    Reset,
}

/// What of the player is observed, and what it is told as.
fn of_the_player() -> [(&'static NSString, Event); 7] {
    [
        (ns_string!("status"), Event::Player),
        (ns_string!("timeControlStatus"), Event::Control),
        (ns_string!("currentItem"), Event::Item),
        (ns_string!("currentItem.status"), Event::Ready),
        (ns_string!("currentItem.duration"), Event::Facts),
        (ns_string!("currentItem.presentationSize"), Event::Facts),
        (ns_string!("currentItem.loadedTimeRanges"), Event::Facts),
    ]
}

/// What of the layer is.
fn of_the_layer() -> [(&'static NSString, Event); 1] {
    [(ns_string!("readyForDisplay"), Event::Picture)]
}

/// What an item is notified of, and the method that hears it.
fn of_an_item() -> [(&'static NSNotificationName, Sel); 3] {
    // SAFETY: constants of the framework's.
    unsafe {
        [
            (AVPlayerItemDidPlayToEndTimeNotification, sel!(itemEnded:)),
            (
                AVPlayerItemFailedToPlayToEndTimeNotification,
                sel!(itemBroke:),
            ),
            (AVPlayerItemTimeJumpedNotification, sel!(itemJumped:)),
        ]
    }
}

define_class!(
    // SAFETY: `NSObject` has no subclassing requirements. The methods may come on any thread: all
    // they touch is the mail, which is shared.
    #[unsafe(super(NSObject))]
    #[name = "FLUIVideoHearing"]
    #[ivars = ContainedIvars<Mail<Event>>]
    pub(super) struct Hearing;

    // SAFETY: `NSObjectProtocol` has no requirements of its own.
    unsafe impl NSObjectProtocol for Hearing {}

    /// Each method is found by its selector.
    impl Hearing {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe_value(
            &self,
            path: Option<&NSString>,
            _: Option<&AnyObject>,
            _: Option<&AnyObject>,
            _: *mut c_void,
        ) {
            self.told("observeValueForKeyPath:", || {
                let all = of_the_player().into_iter().chain(of_the_layer());
                let mut all = all.filter(|(of, _)| path.is_some_and(|path| path.isEqualToString(of)));
                all.next().map(|(_, event)| event)
            });
        }

        #[unsafe(method(itemEnded:))]
        fn ended(&self, _: &NSNotification) {
            self.told("itemEnded:", || Some(Event::End));
        }

        #[unsafe(method(itemJumped:))]
        fn jumped(&self, _: &NSNotification) {
            self.told("itemJumped:", || Some(Event::Jumped));
        }

        #[unsafe(method(itemBroke:))]
        fn broke(&self, notification: &NSNotification) {
            self.told("itemBroke:", || {
                // SAFETY: a constant of the framework's.
                let key = unsafe { AVPlayerItemFailedToPlayToEndTimeErrorKey };
                let told = notification.userInfo();
                let error = told.and_then(|told| told.objectForKey(key));
                let error = error.and_then(|error| error.downcast::<NSError>().ok());
                let (kind, words) = failure::kind(error.as_deref());
                Some(Event::Broke(kind, words))
            });
        }
    }

    #[cfg(target_os = "ios")]
    impl Hearing {
        #[unsafe(method(rateChanged:))]
        fn rate_changed(&self, notification: &NSNotification) {
            self.told("rateChanged:", || {
                super::sound::why_the_rate_changed(notification).map(Event::Stopped)
            });
        }

        #[unsafe(method(soundInterrupted:))]
        fn sound_interrupted(&self, notification: &NSNotification) {
            self.told("soundInterrupted:", || {
                super::sound::what_interrupted(notification)
            });
        }

        #[unsafe(method(servicesReset:))]
        fn services_reset(&self, _: &NSNotification) {
            self.told("servicesReset:", || Some(Event::Reset));
        }
    }
);

impl Hearing {
    pub(super) fn new(mail: Mail<Event>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(ContainedIvars::new(mail));
        // SAFETY: `NSObject`'s `init`, on an instance whose ivars are set.
        unsafe { msg_send![super(this), init] }
    }

    fn told(&self, entry: &'static str, what: impl FnOnce() -> Option<Event>) {
        os_entry(entry, (), AfterPanic::Answer(|()| ()), || {
            if let Some(event) = what() {
                self.ivars().put(event);
            }
        });
    }

    /// Hears of the player and of its layer, until [`forget`](Self::forget).
    pub(super) fn hear(&self, player: &NSObject, layer: &NSObject) {
        for (of, path) in Self::observed(player, layer) {
            // SAFETY: this object implements `observeValueForKeyPath:ofObject:change:context:`, and
            // is taken away before it or what it observes goes (`forget`). It has one observation
            // of each, so the context is null.
            unsafe {
                of.addObserver_forKeyPath_options_context(
                    self,
                    path,
                    NSKeyValueObservingOptions::empty(),
                    std::ptr::null_mut(),
                );
            }
        }
    }

    /// Undoes [`hear`](Self::hear) and every [`hear_item`](Self::hear_item), once.
    pub(super) fn forget(&self, player: &NSObject, layer: &NSObject) {
        for (of, path) in Self::observed(player, layer) {
            // SAFETY: `hear` added the observer for this path.
            unsafe { of.removeObserver_forKeyPath(self, path) };
        }
        // SAFETY: the object is live, and is told nothing after this.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(self) };
    }

    fn observed<'a>(
        player: &'a NSObject,
        layer: &'a NSObject,
    ) -> impl Iterator<Item = (&'a NSObject, &'static NSString)> {
        let player = of_the_player().map(|(path, _)| (player, path));
        let layer = of_the_layer().map(|(path, _)| (layer, path));
        player.into_iter().chain(layer)
    }

    /// Hears of how `item` goes on.
    pub(super) fn hear_item(&self, item: &AVPlayerItem) {
        for (name, method) in of_an_item() {
            self.hear_of(name, method, item);
        }
    }

    /// Undoes [`hear_item`](Self::hear_item): a film that goes round has another item each time.
    pub(super) fn forget_item(&self, item: &AVPlayerItem) {
        for (name, _) in of_an_item() {
            // SAFETY: the object is live, and so is the item.
            unsafe {
                NSNotificationCenter::defaultCenter().removeObserver_name_object(
                    self,
                    Some(name),
                    Some(item),
                );
            }
        }
    }

    /// Has `method`, which is one of the above, called for each `name` of `of`.
    pub(super) fn hear_of(&self, name: &NSNotificationName, method: Sel, of: &AnyObject) {
        // SAFETY: the method takes one notification, and the centre lets this object go before it
        // goes itself (`forget`).
        unsafe {
            NSNotificationCenter::defaultCenter().addObserver_selector_name_object(
                self,
                method,
                Some(name),
                Some(of),
            );
        }
    }
}
