//! Notifications on macOS and iOS, through the UserNotifications framework:
//! what a press opens and which buttons a notification registers are rules
//! over plain values, tested on every host; the framework's calls are in
//! `foundation`.

use crate::notifications::{
    NotificationButton, NotificationError, NotificationPermission, PermissionAnswer,
};

/// `UNNotificationDefaultActionIdentifier`'s value: the notification itself
/// was pressed.
const PRESSED: &str = "com.apple.UNNotificationDefaultActionIdentifier";

/// The link a press opens, where `action` is what the system says was pressed
/// and `links` holds the notification's own link and then each button's;
/// `None` for a press that opens nothing (the notification dismissed) and for
/// a button the notification does not have.
fn pressed<'a>(action: &str, links: &'a [String]) -> Option<&'a str> {
    let place = if action == PRESSED {
        0
    } else {
        action.parse::<usize>().ok()?.checked_add(1)?
    };
    links.get(place).map(String::as_str)
}

/// What `ask` answers after the system's question, which ended with `error`;
/// `None` for what the settings say. A system that would not ask at all may
/// go on saying there that nobody was asked, and an application that asks
/// while that is so would never stop.
fn said(error: Option<NotificationError>) -> Option<PermissionAnswer> {
    match error? {
        NotificationError::Denied => Some(Ok(NotificationPermission::Denied)),
        error => Some(Err(error)),
    }
}

/// The id of the category that has these buttons: Apple's notifications name
/// a set of buttons registered beforehand. The labels themselves with their
/// lengths, so that two sets of labels never share one.
fn category(buttons: &[NotificationButton]) -> String {
    use std::fmt::Write as _;

    buttons.iter().fold(String::new(), |mut id, button| {
        write!(id, "{}:{}", button.label.len(), button.label)
            .expect("BUG: a String takes what is written to it");
        id
    })
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(crate) use foundation::provision;
#[cfg(target_os = "ios")]
pub(crate) use foundation::set_badge;

#[cfg(any(target_os = "macos", target_os = "ios"))]
#[expect(
    unsafe_code,
    reason = "UserNotifications by class name: macOS 10.13 has no such framework to link"
)]
mod foundation {
    use std::ptr::NonNull;
    use std::rc::Rc;
    use std::sync::mpsc;
    use std::time::Duration;

    use block2::{DynBlock, RcBlock};
    use flui_foundation::panic::{AfterPanic, ContainedIvars, os_entry};
    use flui_platform::capability::{CompletionSource, ProviderContext, Resolver, RunAppLinks};
    use flui_platform::{Unsupported, UnsupportedReason};
    use objc2::rc::{Retained, Weak};
    use objc2::runtime::{AnyClass, AnyObject, Sel};
    use objc2::{AnyThread as _, DefinedClass as _, Message as _, define_class, msg_send, sel};
    use objc2_foundation::{
        NSArray, NSBundle, NSDictionary, NSError, NSObject, NSOperatingSystemVersion,
        NSProcessInfo, NSSet, NSString,
    };

    use super::{category, pressed};
    use crate::apple::{ErrorCode, error_code, failure, main_thread};
    use crate::notifications::lane::{LaneNotifications, NotificationCentre, blocking};
    use crate::notifications::{
        Notification, NotificationBackend, NotificationButton, NotificationCapability,
        NotificationChange, NotificationError, NotificationId, NotificationPermission,
        Notifications, PermissionAnswer,
    };
    use crate::off_owner::OffOwner;
    use crate::providers::Provision;

    /// Where a notification keeps its links, in its `userInfo`.
    const LINKS: &str = "flui.links";
    /// The most categories kept registered: past it only those of the
    /// notifications still shown stay.
    const MAX_CATEGORIES: usize = 64;
    /// How long the notification service has to answer a call.
    const ANSWER: Duration = Duration::from_secs(10);
    /// `UNErrorCodeNotificationsNotAllowed`.
    const NOT_ALLOWED: isize = 1;
    /// `UNAuthorizationOptionBadge | Sound | Alert`: the badge is the count of
    /// the launcher entry, which the same question decides.
    const ASKED_FOR: usize = 1 | 1 << 1 | 1 << 2;
    /// `UNNotificationActionOptionForeground`: the application opens.
    const FOREGROUND: usize = 1 << 2;

    /// What a [`Listener`] knows.
    struct Hearing {
        links: RunAppLinks,
        /// How a notification of ours shows while the application is in front.
        shown: usize,
        /// Who listened before, for what is not ours.
        before: Option<Weak<AnyObject>>,
    }

    define_class!(
        /// Hears the presses of this provider's notifications, and shows one
        /// while the application is in front too. The rest, another library's
        /// pushes among them, goes to whoever listened before.
        #[unsafe(super(NSObject))]
        #[name = "FluiSystemNotificationListener"]
        #[ivars = ContainedIvars<Hearing>]
        struct Listener;

        /// `UNUserNotificationCenterDelegate`'s methods, which the centre
        /// finds by name.
        impl Listener {
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                centre: &AnyObject,
                notification: &AnyObject,
                show: &DynBlock<dyn Fn(usize)>,
            ) {
                os_entry(
                    "userNotificationCenter:willPresentNotification:",
                    show,
                    AfterPanic::Answer(|show: &DynBlock<dyn Fn(usize)>| show.call((0,))),
                    || self.present(centre, notification, show),
                );
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                centre: &AnyObject,
                response: &AnyObject,
                done: &DynBlock<dyn Fn()>,
            ) {
                os_entry(
                    "userNotificationCenter:didReceiveNotificationResponse:",
                    done,
                    AfterPanic::Answer(|done: &DynBlock<dyn Fn()>| done.call(())),
                    || self.press(centre, response, done),
                );
            }

            #[unsafe(method(userNotificationCenter:openSettingsForNotification:))]
            fn open_settings(&self, centre: &AnyObject, notification: Option<&AnyObject>) {
                os_entry(
                    "userNotificationCenter:openSettingsForNotification:",
                    (),
                    AfterPanic::Answer(|()| ()),
                    || self.hand_on_settings(centre, notification),
                );
            }
        }
    );

    impl Listener {
        /// Who listened before, if they have the method `selector`.
        fn before(&self, selector: Sel) -> Option<Retained<AnyObject>> {
            let before = self.ivars().before.as_ref()?.load()?;
            // SAFETY: a method of every `NSObject`, which a delegate is.
            let has: bool = unsafe { msg_send![&*before, respondsToSelector: selector] };
            has.then_some(before)
        }

        fn present(
            &self,
            centre: &AnyObject,
            notification: &AnyObject,
            show: &DynBlock<dyn Fn(usize)>,
        ) {
            if links_of(notification).is_some() {
                return show.call((self.ivars().shown,));
            }
            let selector =
                sel!(userNotificationCenter:willPresentNotification:withCompletionHandler:);
            match self.before(selector) {
                // SAFETY: the delegate's own method, with what the centre
                // handed this one.
                Some(before) => unsafe {
                    let () = msg_send![
                        &*before,
                        userNotificationCenter: centre,
                        willPresentNotification: notification,
                        withCompletionHandler: show
                    ];
                },
                None => show.call((0,)),
            }
        }

        fn press(&self, centre: &AnyObject, response: &AnyObject, done: &DynBlock<dyn Fn()>) {
            // SAFETY: getters of `UNNotificationResponse`, never null.
            let (action, notification) = unsafe {
                let action: Retained<NSString> = msg_send![response, actionIdentifier];
                let notification: Retained<AnyObject> = msg_send![response, notification];
                (action.to_string(), notification)
            };
            let Some(links) = links_of(&notification) else {
                let selector = sel!(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:);
                return match self.before(selector) {
                    // SAFETY: as in `present`.
                    Some(before) => unsafe {
                        let () = msg_send![
                            &*before,
                            userNotificationCenter: centre,
                            didReceiveNotificationResponse: response,
                            withCompletionHandler: done
                        ];
                    },
                    None => done.call(()),
                };
            };
            if let Some(link) = pressed(&action, &links) {
                self.open(link);
            }
            done.call(());
        }

        /// The settings of an application that said it has a page of them,
        /// which this provider never does.
        fn hand_on_settings(&self, centre: &AnyObject, notification: Option<&AnyObject>) {
            let selector = sel!(userNotificationCenter:openSettingsForNotification:);
            if let Some(before) = self.before(selector) {
                // SAFETY: as in `present`.
                unsafe {
                    let () = msg_send![
                        &*before,
                        userNotificationCenter: centre,
                        openSettingsForNotification: notification
                    ];
                }
            }
        }

        fn open(&self, link: &str) {
            let opened = self
                .ivars()
                .links
                .get()
                .map_err(|refused| refused.to_string())
                .and_then(|app| {
                    app.open(link.to_owned())
                        .map_err(|refused| refused.to_string())
                });
            if let Err(refused) = opened {
                tracing::warn!(
                    target: "flui_system::apple",
                    refused,
                    "the link of a pressed notification is not opened"
                );
            }
        }
    }

    /// The links a notification of this provider carries; `None` for another
    /// library's.
    fn links_of(notification: &AnyObject) -> Option<Vec<String>> {
        // SAFETY: getters of `UNNotification`, of the request it was and of
        // its content, never null.
        let info: Retained<NSDictionary> = unsafe {
            let request: Retained<AnyObject> = msg_send![notification, request];
            let content: Retained<AnyObject> = msg_send![&*request, content];
            msg_send![&*content, userInfo]
        };
        let links = info
            .objectForKey(&NSString::from_str(LINKS))?
            .downcast::<NSArray>()
            .ok()?;
        Some(
            links
                .to_vec()
                .into_iter()
                .filter_map(|link| link.downcast::<NSString>().ok())
                .map(|link| link.to_string())
                .collect(),
        )
    }

    /// The listener on the notification centre while this lives; whoever
    /// listened before is back after it.
    struct Listening(Retained<Listener>);

    impl Listening {
        /// Hear the presses of this application from now on. The centre holds
        /// its delegate weakly, this holds it.
        fn start(links: RunAppLinks) -> Result<Self, UnsupportedReason> {
            let centre = centre().map_err(|refused| refused.reason)?;
            let before = delegate(&centre);
            let hearing = Hearing {
                links,
                shown: shown_in_front(),
                before: before.as_ref().map(Weak::from_retained),
            };
            let listener = Listener::alloc().set_ivars(ContainedIvars::new(hearing));
            // SAFETY: `NSObject`'s `init`, on an instance whose ivars are set.
            let listener: Retained<Listener> = unsafe { msg_send![super(listener), init] };
            // SAFETY: a setter of a weak reference to an object that has the
            // delegate's methods with their types.
            unsafe {
                let () = msg_send![&*centre, setDelegate: &*listener];
            }
            Ok(Self(listener))
        }
    }

    impl Drop for Listening {
        fn drop(&mut self) {
            let Ok(centre) = centre() else { return };
            let ours: *const AnyObject = Retained::as_ptr(&self.0).cast();
            if delegate(&centre).is_none_or(|now| !std::ptr::eq(Retained::as_ptr(&now), ours)) {
                return;
            }
            let before = self.0.ivars().before.as_ref().and_then(Weak::load);
            // SAFETY: a setter of a weak reference; what it takes was the
            // delegate before.
            unsafe {
                let () = msg_send![&*centre, setDelegate: before.as_deref()];
            }
        }
    }

    fn delegate(centre: &AnyObject) -> Option<Retained<AnyObject>> {
        // SAFETY: a getter of the centre, null while nobody listens.
        unsafe { msg_send![centre, delegate] }
    }

    /// Put `count` on the application's icon without touching what is shown,
    /// where the system can: from iOS 16 on.
    #[cfg(target_os = "ios")]
    pub(crate) fn set_badge(count: isize) -> bool {
        let Ok(centre) = centre() else { return false };
        // SAFETY: a method of every `NSObject`.
        let can: bool = unsafe {
            msg_send![&*centre, respondsToSelector: sel!(setBadgeCount:withCompletionHandler:)]
        };
        if can {
            // SAFETY: the centre's own method, whose handler may be null.
            unsafe {
                let () = msg_send![
                    &*centre,
                    setBadgeCount: count,
                    withCompletionHandler: Option::<&DynBlock<dyn Fn(*mut NSError)>>::None
                ];
            }
        }
        can
    }

    /// How a notification shows while the application is in front:
    /// `Banner | List | Sound`, or `Alert | Sound` before macOS 11.
    fn shown_in_front() -> usize {
        let eleven = NSOperatingSystemVersion {
            majorVersion: 11,
            minorVersion: 0,
            patchVersion: 0,
        };
        if NSProcessInfo::processInfo().isOperatingSystemAtLeastVersion(eleven) {
            1 << 4 | 1 << 3 | 1 << 1
        } else {
            1 << 2 | 1 << 1
        }
    }

    /// A class of UserNotifications; `None` where the system has none (macOS
    /// 10.13).
    fn class(name: &std::ffi::CStr) -> Option<&'static AnyClass> {
        AnyClass::get(name).or_else(|| {
            // SAFETY: a system framework's path, NUL-terminated; it is never
            // closed, so its classes stay.
            unsafe {
                libc::dlopen(
                    c"/System/Library/Frameworks/UserNotifications.framework/UserNotifications"
                        .as_ptr(),
                    libc::RTLD_LAZY,
                )
            };
            AnyClass::get(name)
        })
    }

    /// The application's notification centre. The framework raises in a
    /// process without a bundle identifier, so one is refused here.
    fn centre() -> Result<Retained<AnyObject>, Unsupported> {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return Err(Unsupported::new(UnsupportedReason::NotDeclared {
                what: "a bundle identifier: the application runs outside the bundle \
                       `flui build` makes",
            }));
        }
        let class = class(c"UNUserNotificationCenter")
            .ok_or(Unsupported::new(UnsupportedReason::NotOnThisDevice))?;
        // SAFETY: a class method that answers the shared centre, which any
        // thread may use.
        Ok(unsafe { msg_send![class, currentNotificationCenter] })
    }

    /// What the centre answers a call that hands `call` its answer's way.
    fn answered<T>(call: impl FnOnce(&AnyObject, mpsc::Sender<T>)) -> Result<T, NotificationError> {
        let (answer, answered) = mpsc::channel();
        call(&*centre()?, answer);
        answered
            .recv_timeout(ANSWER)
            .map_err(|_| NotificationError::Failed(failure(ErrorCode::Posix(libc::ETIMEDOUT))))
    }

    /// Ids as the framework takes them.
    fn ids(id: &NotificationId) -> Retained<NSArray<NSString>> {
        NSArray::from_retained_slice(&[NSString::from_str(id.as_str())])
    }

    /// The notification centre off the owner thread, one call at a time: the
    /// process has one, which each call asks for.
    struct AppleCentre;

    impl AppleCentre {
        fn read_permission() -> PermissionAnswer {
            let status: isize = answered(|centre, answer| {
                let block = RcBlock::new(move |settings: NonNull<AnyObject>| {
                    os_entry(
                        "getNotificationSettings",
                        (),
                        AfterPanic::Answer(|()| ()),
                        || {
                            // SAFETY: the settings live for the block's call.
                            let status =
                                unsafe { msg_send![settings.as_ref(), authorizationStatus] };
                            let _ = answer.send(status);
                        },
                    );
                });
                // SAFETY: the centre copies the block, whose type is the
                // handler's.
                unsafe { msg_send![centre, getNotificationSettingsWithCompletionHandler: &*block] }
            })?;
            Ok(match status {
                0 => NotificationPermission::NotAsked,
                1 => NotificationPermission::Denied,
                // Authorized, provisional and an App Clip's.
                _ => NotificationPermission::Granted,
            })
        }

        /// The categories registered, or those of what is shown.
        fn categories(shown: bool) -> Result<Vec<String>, NotificationError> {
            answered(|centre, answer| {
                let send = move |found: Vec<String>| {
                    let _ = answer.send(found);
                };
                if shown {
                    let block = RcBlock::new(move |shown: NonNull<NSArray<AnyObject>>| {
                        os_entry(
                            "getDeliveredNotifications",
                            (),
                            AfterPanic::Answer(|()| ()),
                            || {
                                // SAFETY: the array lives for the block's call.
                                send(
                                    unsafe { shown.as_ref() }
                                        .iter()
                                        .map(shown_category)
                                        .collect(),
                                );
                            },
                        );
                    });
                    // SAFETY: the centre copies the block, whose type is the
                    // handler's.
                    unsafe {
                        let () = msg_send![
                            centre,
                            getDeliveredNotificationsWithCompletionHandler: &*block
                        ];
                    }
                } else {
                    let block = RcBlock::new(move |all: NonNull<NSSet<AnyObject>>| {
                        os_entry(
                            "getNotificationCategories",
                            (),
                            AfterPanic::Answer(|()| ()),
                            || {
                                // SAFETY: the set lives for the block's call.
                                send(
                                    unsafe { all.as_ref() }
                                        .iter()
                                        .map(|category| identifier(&category))
                                        .collect(),
                                );
                            },
                        );
                    });
                    // SAFETY: as above.
                    unsafe {
                        let () = msg_send![
                            centre,
                            getNotificationCategoriesWithCompletionHandler: &*block
                        ];
                    }
                }
            })
        }

        /// Register the category `id` with `buttons`, beside those there are:
        /// the ones shown keep their buttons only while theirs is.
        fn register(id: &str, buttons: &[NotificationButton]) -> Result<(), NotificationError> {
            let registered = Self::categories(false)?;
            if registered.iter().any(|known| known == id) {
                return Ok(());
            }
            let kept = if registered.len() < MAX_CATEGORIES {
                registered
            } else {
                Self::categories(true)?
            };
            let made = made_category(id, buttons).ok_or(UNAVAILABLE)?;
            answered(|centre, answer| {
                let setter = centre.retain();
                let block = RcBlock::new(move |all: NonNull<NSSet<AnyObject>>| {
                    os_entry(
                        "getNotificationCategories",
                        (),
                        AfterPanic::Answer(|()| ()),
                        || {
                            // SAFETY: the set lives for the block's call.
                            let mut next: Vec<_> = unsafe { all.as_ref() }
                                .iter()
                                .filter(|known| kept.contains(&identifier(known)))
                                .collect();
                            next.push(made.clone());
                            let next = NSSet::from_retained_slice(&next);
                            // SAFETY: a set of `UNNotificationCategory`, which
                            // the centre copies.
                            unsafe {
                                let () = msg_send![&*setter, setNotificationCategories: &*next];
                            }
                            let _ = answer.send(());
                        },
                    );
                });
                // SAFETY: the centre copies the block, whose type is the
                // handler's.
                unsafe {
                    let () =
                        msg_send![centre, getNotificationCategoriesWithCompletionHandler: &*block];
                }
            })
        }

        fn show(id: &NotificationId, notification: &Notification) -> NotificationChange {
            let content = content(notification).ok_or(UNAVAILABLE)?;
            if !notification.buttons.is_empty() {
                let category = category(&notification.buttons);
                Self::register(&category, &notification.buttons)?;
                // SAFETY: a setter of the content, which copies the string.
                unsafe {
                    let () = msg_send![
                        &*content,
                        setCategoryIdentifier: &*NSString::from_str(&category)
                    ];
                }
            }
            let class = class(c"UNNotificationRequest").ok_or(UNAVAILABLE)?;
            // SAFETY: the class's own constructor, shown at once with no
            // trigger; it copies the content.
            let request: Retained<AnyObject> = unsafe {
                msg_send![
                    class,
                    requestWithIdentifier: &*NSString::from_str(id.as_str()),
                    content: &*content,
                    trigger: Option::<&AnyObject>::None
                ]
            };
            answered(|centre, answer| {
                let block = RcBlock::new(move |error: *mut NSError| {
                    os_entry(
                        "addNotificationRequest",
                        (),
                        AfterPanic::Answer(|()| ()),
                        || {
                            // SAFETY: null, or an error that lives for the
                            // block's call.
                            let error = unsafe { error.as_ref() };
                            let _ = answer.send(error.map_or(Ok(()), |error| Err(failed(error))));
                        },
                    );
                });
                // SAFETY: the centre copies the block, whose type is the
                // handler's.
                unsafe {
                    let () = msg_send![
                        centre,
                        addNotificationRequest: &*request,
                        withCompletionHandler: &*block
                    ];
                }
            })?
        }
    }

    /// The framework is there and a class of it is not.
    const UNAVAILABLE: NotificationError =
        NotificationError::Unsupported(Unsupported::new(UnsupportedReason::NotOnThisDevice));

    fn failed(error: &NSError) -> NotificationError {
        if error.domain().to_string() == "UNErrorDomain" && error.code() == NOT_ALLOWED {
            return NotificationError::Denied;
        }
        NotificationError::Failed(failure(error_code(error)))
    }

    /// Why the centre did not ask the user. The settings may still say that
    /// nobody was asked, so the error is told here.
    fn refused(error: &NSError) -> NotificationError {
        tracing::warn!(
            target: "flui_system::apple",
            domain = %error.domain(),
            code = error.code(),
            "the system did not ask the user for notifications"
        );
        failed(error)
    }

    fn identifier(category: &AnyObject) -> String {
        // SAFETY: a getter of `UNNotificationCategory`, never null.
        let id: Retained<NSString> = unsafe { msg_send![category, identifier] };
        id.to_string()
    }

    /// The category of a notification that is shown.
    #[expect(clippy::needless_pass_by_value, reason = "an iterator's item")]
    fn shown_category(notification: Retained<AnyObject>) -> String {
        // SAFETY: getters of `UNNotification`, of its request and of its
        // content, never null.
        let id: Retained<NSString> = unsafe {
            let request: Retained<AnyObject> = msg_send![&*notification, request];
            let content: Retained<AnyObject> = msg_send![&*request, content];
            msg_send![&*content, categoryIdentifier]
        };
        id.to_string()
    }

    fn made_category(id: &str, buttons: &[NotificationButton]) -> Option<Retained<AnyObject>> {
        let action = class(c"UNNotificationAction")?;
        let category = class(c"UNNotificationCategory")?;
        let actions: Vec<Retained<AnyObject>> = buttons
            .iter()
            .enumerate()
            .map(|(place, button)| {
                // SAFETY: the class's own constructor, which copies both
                // strings.
                unsafe {
                    msg_send![
                        action,
                        actionWithIdentifier: &*NSString::from_str(&place.to_string()),
                        title: &*NSString::from_str(&button.label),
                        options: FOREGROUND
                    ]
                }
            })
            .collect();
        let intents = NSArray::<NSString>::new();
        // SAFETY: the class's own constructor, which copies its arrays.
        Some(unsafe {
            msg_send![
                category,
                categoryWithIdentifier: &*NSString::from_str(id),
                actions: &*NSArray::from_retained_slice(&actions),
                intentIdentifiers: &*intents,
                options: 0_usize
            ]
        })
    }

    /// The text, the sound and the links of `notification`.
    fn content(notification: &Notification) -> Option<Retained<AnyObject>> {
        let class = class(c"UNMutableNotificationContent")?;
        let sound = self::class(c"UNNotificationSound")?;
        let links: Vec<_> = std::iter::once(&notification.link)
            .chain(notification.buttons.iter().map(|button| &button.link))
            .map(|link| NSString::from_str(link))
            .collect();
        let info = NSDictionary::from_retained_objects(
            &[&*NSString::from_str(LINKS)],
            &[NSArray::from_retained_slice(&links)],
        );
        // SAFETY: `new` of a class whose instances take these setters, each of
        // which copies its value; the dictionary holds property list types.
        unsafe {
            let content: Retained<AnyObject> = msg_send![class, new];
            let () = msg_send![&*content, setTitle: &*NSString::from_str(&notification.title)];
            if let Some(body) = &notification.body {
                let () = msg_send![&*content, setBody: &*NSString::from_str(body)];
            }
            let sound: Retained<AnyObject> = msg_send![sound, defaultSound];
            let () = msg_send![&*content, setSound: &*sound];
            let () = msg_send![&*content, setUserInfo: &*info];
            Some(content)
        }
    }

    impl NotificationCentre for AppleCentre {
        async fn post(
            &self,
            id: &NotificationId,
            notification: Notification,
        ) -> NotificationChange {
            if Self::read_permission()? != NotificationPermission::Granted {
                return Err(NotificationError::Denied);
            }
            Self::show(id, &notification)
        }

        async fn withdraw(&self, id: &NotificationId) -> NotificationChange {
            let (centre, ids) = (centre()?, ids(id));
            // SAFETY: both take an array of strings, which they copy.
            unsafe {
                let () =
                    msg_send![&*centre, removePendingNotificationRequestsWithIdentifiers: &*ids];
                let () = msg_send![&*centre, removeDeliveredNotificationsWithIdentifiers: &*ids];
            }
            Ok(())
        }

        async fn permission(&self) -> PermissionAnswer {
            Self::read_permission()
        }
    }

    /// Apple's notifications: posted, withdrawn and read in the lane; asked
    /// for outside it, since a user may take as long as they like.
    struct AppleNotifications {
        lane: Rc<LaneNotifications>,
        completions: CompletionSource,
        /// Hears the presses while the run's providers live.
        _listening: Rc<Listening>,
    }

    impl NotificationBackend for AppleNotifications {
        fn post(
            &self,
            id: NotificationId,
            notification: Notification,
            answer: Resolver<NotificationChange>,
        ) {
            self.lane.post(id, notification, answer);
        }

        fn withdraw(&self, id: NotificationId, answer: Resolver<NotificationChange>) {
            self.lane.withdraw(id, answer);
        }

        fn permission(&self, answer: Resolver<PermissionAnswer>) {
            self.lane.permission(answer);
        }

        fn ask(&self, answer: Resolver<PermissionAnswer>) {
            let Ok(centre) = centre() else {
                // The owner retiring first leaves nothing waiting.
                let _ = answer.resolve(Err(UNAVAILABLE));
                return;
            };
            let (asked, said) = self.completions.pending::<Option<NotificationError>>();
            let said = flui_foundation::sync::CrossThreadMutex::new(Some(said));
            // What was granted is read from the settings after.
            let block = RcBlock::new(move |_granted: objc2::runtime::Bool, error: *mut NSError| {
                os_entry(
                    "requestAuthorization",
                    (),
                    AfterPanic::Answer(|()| ()),
                    || {
                        let said = said.lock().take();
                        if let Some(said) = said {
                            // SAFETY: null, or an error that lives for the
                            // block's call.
                            let error = unsafe { error.as_ref() };
                            let _ = said.resolve(error.map(refused));
                        }
                    },
                );
            });
            // SAFETY: the centre copies the block, whose type is the
            // handler's, and calls it from a thread of its own.
            unsafe {
                let () = msg_send![
                    &*centre,
                    requestAuthorizationWithOptions: ASKED_FOR,
                    completionHandler: &*block
                ];
            }
            let lane = Rc::clone(&self.lane);
            let mut answer = Some(answer);
            asked.on_complete(move |ended| {
                let Some(answer) = answer.take() else {
                    return;
                };
                // An abandoned question leaves its caller told the same.
                let Ok(error) = ended else { return };
                match super::said(error) {
                    Some(said) => {
                        let _ = answer.resolve(said);
                    }
                    None => lane.permission(answer),
                }
            });
        }
    }

    /// The notifications of this run, whose presses open `links`: heard from
    /// now on, before the launch ends, since the press that started the
    /// application comes as it does.
    pub(crate) fn provision(links: &RunAppLinks) -> Provision<NotificationCapability> {
        let listening = match main_thread::<NotificationCapability>() {
            Ok(_) => Listening::start(links.clone()),
            Err(refused) => Err(refused.reason),
        };
        let listening = match listening {
            Ok(listening) => Rc::new(listening),
            Err(reason) => return Provision::unavailable(reason),
        };
        Provision::provided(move |ctx: &ProviderContext<'_>| {
            main_thread::<NotificationCapability>()?;
            let lane = LaneNotifications::new(
                ctx,
                blocking(OffOwner::clone(&OffOwner::of(ctx)), || AppleCentre),
            );
            Notifications::try_new(
                AppleNotifications {
                    lane: Rc::new(lane),
                    completions: ctx.completions().clone(),
                    _listening: Rc::clone(&listening),
                },
                ctx,
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{PRESSED, category, pressed, said};
    use crate::notifications::{Notification, NotificationError, NotificationPermission};

    /// The notification opens its own link, a button its own by its place, and
    /// a dismissal or a button of another version of the application nothing.
    #[test]
    fn a_press_opens_the_link_of_what_was_pressed() {
        let links = ["myapp:///", "myapp:///yes", "myapp:///no"].map(str::to_owned);
        for (action, link) in [
            (PRESSED, Some("myapp:///")),
            ("0", Some("myapp:///yes")),
            ("1", Some("myapp:///no")),
            ("2", None),
            ("18446744073709551615", None),
            ("com.apple.UNNotificationDismissActionIdentifier", None),
        ] {
            assert_eq!(pressed(action, &links), link, "{action}");
        }
        assert_eq!(pressed(PRESSED, &[]), None);
    }

    /// The settings speak for a question that was put; a system that would not
    /// put it has denied, and any other failure is told.
    #[test]
    fn a_question_the_system_would_not_put_is_answered() {
        assert_eq!(said(None), None);
        assert_eq!(
            said(Some(NotificationError::Denied)),
            Some(Ok(NotificationPermission::Denied))
        );
        let failed = NotificationError::Failed(flui_platform::SystemFailure::Framework(3));
        assert_eq!(said(Some(failed)), Some(Err(failed)));
    }

    /// Two notifications share a category only where every label is the same,
    /// in the same order.
    #[test]
    fn a_category_is_its_labels() {
        let of = |labels: &[&str]| {
            let notification = labels
                .iter()
                .fold(Notification::new("Mail", "myapp:///"), |made, label| {
                    made.button(*label, "myapp:///press")
                });
            category(&notification.buttons)
        };
        assert_eq!(of(&["Yes", "No"]), of(&["Yes", "No"]));
        for other in [&["No", "Yes"][..], &["Yes"], &["Yes2:No"], &["YesNo"]] {
            assert_ne!(of(&["Yes", "No"]), of(other), "{other:?}");
        }
    }
}
