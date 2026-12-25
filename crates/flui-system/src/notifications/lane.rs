//! Notifications of a system asked off the owner thread and one request at a
//! time ([`crate::lane`]), so a notification posted twice and then withdrawn
//! is down.

use flui_platform::capability::{ProviderContext, Resolver};
use flui_platform::{Unsupported, UnsupportedReason};

use super::{
    Notification, NotificationBackend, NotificationChange, NotificationId, PermissionAnswer,
};
use crate::lane::{self, Lane, Service};

/// A system's notifications.
///
/// A system whose calls block (a Windows toast) answers a future that is ready
/// at its first poll, which `blocking` runs; the portal's waits on the
/// portal's executor.
pub(crate) trait NotificationCentre: Send + Sync + 'static {
    fn post(
        &self,
        id: &NotificationId,
        notification: Notification,
    ) -> impl Future<Output = NotificationChange> + Send;
    fn withdraw(&self, id: &NotificationId) -> impl Future<Output = NotificationChange> + Send;
    fn permission(&self) -> impl Future<Output = PermissionAnswer> + Send;
    /// Ask the user, where the system lets this place ask them; then what they
    /// said. A system that asks nothing answers its permission.
    fn ask(&self) -> impl Future<Output = PermissionAnswer> + Send {
        self.permission()
    }
}

/// One request, with where its answer goes.
pub(crate) enum Request {
    Post(NotificationId, Notification, Resolver<NotificationChange>),
    Withdraw(NotificationId, Resolver<NotificationChange>),
    Permission(Resolver<PermissionAnswer>),
    Ask(Resolver<PermissionAnswer>),
}

impl Request {
    /// Ask `centre` and answer. The owner retiring first leaves nothing
    /// waiting for the answer.
    async fn run(self, centre: &impl NotificationCentre) {
        match self {
            Self::Post(id, notification, answer) => {
                let _ = answer.resolve(centre.post(&id, notification).await);
            }
            Self::Withdraw(id, answer) => {
                let _ = answer.resolve(centre.withdraw(&id).await);
            }
            Self::Permission(answer) => {
                let _ = answer.resolve(centre.permission().await);
            }
            Self::Ask(answer) => {
                let _ = answer.resolve(centre.ask().await);
            }
        }
    }
}

impl lane::Request for Request {
    fn refuse(self) {
        let refusal = Unsupported::new(UnsupportedReason::Unavailable);
        match self {
            Self::Post(_, _, answer) | Self::Withdraw(_, answer) => {
                let _ = answer.resolve(Err(refusal.into()));
            }
            Self::Permission(answer) | Self::Ask(answer) => {
                let _ = answer.resolve(Err(refusal.into()));
            }
        }
    }
}

/// Ask `centre` for each request of the line, until none is left.
pub(crate) async fn serve(mut service: Service<Request>, centre: impl NotificationCentre) {
    while let Some(request) = service.next() {
        request.run(&centre).await;
    }
}

/// How to serve notifications whose calls block: on a thread that holds one of
/// `places`. `reach` makes the centre there, once a service.
#[cfg(any(test, not(target_os = "linux")))]
pub(crate) fn blocking<C: NotificationCentre>(
    places: crate::off_owner::OffOwner,
    reach: impl Fn() -> C + Send + Sync + 'static,
) -> impl Fn(Service<Request>) + 'static {
    lane::blocking(places, "flui-notifications", move |service| {
        serve(service, reach())
    })
}

/// [`NotificationBackend`] over a [`NotificationCentre`], asked through the
/// runtime's lane.
pub(crate) struct LaneNotifications {
    lane: Lane<Request>,
    start: Box<dyn Fn(Service<Request>)>,
}

impl LaneNotifications {
    /// The lane of the runtime acquiring in `ctx`, each turn of it served as
    /// `start` says.
    pub(crate) fn new(
        ctx: &ProviderContext<'_>,
        start: impl Fn(Service<Request>) + 'static,
    ) -> Self {
        Self {
            lane: Lane::clone(&ctx.runtime_local::<Lane<Request>>()),
            start: Box::new(start),
        }
    }

    fn send(&self, request: Request) {
        self.lane.ask(&*self.start, request);
    }
}

impl NotificationBackend for LaneNotifications {
    fn post(
        &self,
        id: NotificationId,
        notification: Notification,
        answer: Resolver<NotificationChange>,
    ) {
        self.send(Request::Post(id, notification, answer));
    }

    fn withdraw(&self, id: NotificationId, answer: Resolver<NotificationChange>) {
        self.send(Request::Withdraw(id, answer));
    }

    fn permission(&self, answer: Resolver<PermissionAnswer>) {
        self.send(Request::Permission(answer));
    }

    fn ask(&self, answer: Resolver<PermissionAnswer>) {
        self.send(Request::Ask(answer));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, mpsc};

    use flui_foundation::sync::CrossThreadMutex;

    use super::{LaneNotifications, NotificationCentre, blocking};
    use crate::lane::Lane;
    use crate::notifications::{
        Notification, NotificationBackend as _, NotificationChange, NotificationError,
        NotificationId, NotificationPermission, PermissionAnswer,
    };
    use crate::off_owner::OffOwner;
    use crate::testing::owner::TestOwner;

    const CHAT: NotificationId = NotificationId::from_static("chat");

    /// What is shown, once a word came on `go`.
    #[derive(Clone)]
    struct Slow {
        go: Arc<CrossThreadMutex<mpsc::Receiver<()>>>,
        calls: Arc<CrossThreadMutex<Vec<String>>>,
    }

    impl NotificationCentre for Slow {
        async fn post(&self, _: &NotificationId, notification: Notification) -> NotificationChange {
            self.go.lock().recv().ok();
            self.calls.lock().push(notification.title);
            Ok(())
        }

        async fn withdraw(&self, id: &NotificationId) -> NotificationChange {
            self.calls.lock().push(format!("no {}", id.as_str()));
            Ok(())
        }

        async fn permission(&self) -> PermissionAnswer {
            Ok(NotificationPermission::Denied)
        }
    }

    fn over(places: OffOwner, centre: Slow) -> LaneNotifications {
        LaneNotifications {
            lane: Lane::default(),
            start: Box::new(blocking(places, move || centre.clone())),
        }
    }

    /// The system hears the requests as they were made, whatever the first
    /// takes, and asking the user is answered by what is known.
    #[test]
    fn a_withdrawal_comes_after_the_posts_before_it() {
        let owner = TestOwner::new();
        let (go, waits) = mpsc::channel();
        let slow = Slow {
            go: Arc::new(CrossThreadMutex::new(waits)),
            calls: Arc::default(),
        };
        let centre = slow.clone();
        let notifications = over(OffOwner::default(), centre);
        let mut changes = Vec::new();
        for title in ["one", "two"] {
            let (posted, answer) = owner.completions().pending();
            notifications.post(CHAT, Notification::new(title, "myapp:///"), answer);
            changes.push(posted);
        }
        let (withdrawn, answer) = owner.completions().pending();
        notifications.withdraw(CHAT, answer);
        changes.push(withdrawn);
        let (asked, answer) = owner.completions().pending();
        notifications.ask(answer);
        for _ in 0..2 {
            go.send(()).expect("the lane waits");
        }
        for change in changes {
            assert_eq!(owner.settle(change), Ok(Ok(())));
        }
        assert_eq!(owner.settle(asked), Ok(Ok(NotificationPermission::Denied)));
        assert_eq!(*slow.calls.lock(), ["one", "two", "no chat"]);
    }

    /// Where no thread is free the request is refused and can be made again.
    #[test]
    fn a_notification_no_thread_takes_is_refused() {
        let owner = TestOwner::new();
        let places = OffOwner::default();
        let taken: Vec<_> = std::iter::from_fn(|| places.place()).collect();
        let centre = Slow {
            go: Arc::new(CrossThreadMutex::new(mpsc::channel().1)),
            calls: Arc::default(),
        };
        let notifications = over(places, centre);
        let post = || {
            let (posted, answer) = owner.completions().pending();
            notifications.post(CHAT, Notification::new("one", "myapp:///"), answer);
            owner.settle(posted).expect("answered")
        };
        assert!(matches!(
            post(),
            Err(NotificationError::Unsupported(why)) if why.is_retryable()
        ));
        drop(taken);
        assert_eq!(post(), Ok(()));
    }
}
