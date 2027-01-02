//! What a desktop host's first instance keeps of the launches later processes
//! of its application hand it (ADR-0254 §4): the inbox the launches wait in
//! until the owner takes them. The instance is named by the application id
//! itself (`flui_foundation::AppId`), which is a D-Bus well-known name and
//! holds no character a Windows mutex or pipe name reserves. The transport is the host's: the session bus on Linux
//! (`owner::linux::single_instance`), a named pipe on Windows
//! (`owner::windows::single_instance`, whose frame the `frame` module writes and reads).
//!
//! A launch is accepted work: its process waits for the answer and ends only
//! once the application holds the launch. Every launch posted here is either
//! taken, handed to the application and answered, or handed back to its
//! process, which then runs as an instance of its own: when the inbox is
//! full, when the owner's loop has ended, when the owner does not take it
//! within the hold, or when the application cannot hold it.

#[cfg(linux_host)]
pub(crate) use inbox::Delivery;
#[cfg(all(windows, feature = "single-instance"))]
pub(crate) use inbox::MAX_WAITING;
#[cfg(any(linux_host, all(windows, feature = "single-instance")))]
pub(crate) use inbox::hand_on_forwarded;
#[cfg(all(any(linux_host, windows), feature = "single-instance"))]
pub(crate) use inbox::{HOLD, Inbox, OwnerWake};
#[cfg(all(linux_host, feature = "single-instance"))]
pub(crate) use inbox::{LaunchRefusal, PostedLaunch};

#[cfg(any(all(windows, feature = "single-instance"), test))]
pub(crate) mod frame;

#[cfg(any(linux_host, all(windows, feature = "single-instance")))]
mod inbox {
    #![cfg_attr(
        not(feature = "single-instance"),
        expect(
            dead_code,
            reason = "without one instance a Linux host only hands on what no first instance takes"
        )
    )]
    use std::collections::VecDeque;
    use std::future::Future as _;
    use std::pin::Pin;
    use std::sync::Arc;
    use std::task::Poll;
    use std::time::{Duration, Instant};

    use flui_foundation::sync::CrossThreadMutex;
    use tokio::sync::oneshot;

    use flui_platform::OpenedItems;

    use crate::RefusedLinks;
    use crate::owner::app_delivery::AppDelivery;

    /// How many launches wait for the owner at once; a later one is refused.
    pub(crate) const MAX_WAITING: usize = 16;

    /// How long a launch waits for the owner to take it before it is handed
    /// back to its process: a loop that long in one turn is not taking work,
    /// and the launch, which then runs on its own, is never delivered here
    /// too.
    pub(crate) const HOLD: Duration = Duration::from_secs(15);

    /// Wakes the owner so that it takes what waits: the host's own wake (the
    /// owner signal, a message posted to the owner window).
    pub(crate) trait OwnerWake: Send + Sync {
        /// Wake the owner: `false` once its loop no longer takes work.
        fn wake(&self) -> bool;
    }

    /// Why a launch was refused when it was posted.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) enum LaunchRefusal {
        /// [`MAX_WAITING`] launches wait already.
        Full,
        /// The owner's loop has ended.
        Ending,
    }

    impl LaunchRefusal {
        /// The refusal as the launching process hears it.
        pub(crate) const fn reason(self) -> &'static str {
            match self {
                Self::Full => "the running instance is not taking launches",
                Self::Ending => "the running instance is ending",
            }
        }
    }

    /// A launch waiting for the owner, and the claim its caller waits for.
    type Waiting<T> = (T, oneshot::Sender<oneshot::Receiver<RefusedLinks>>);

    /// What the caller of [`Inbox::post`] waits on: the owner's claim of
    /// the launch, which carries the owner's answer to come, and when the
    /// launch reached the instance, from which its hold is measured.
    pub(crate) struct PostedLaunch {
        claimed: oneshot::Receiver<oneshot::Receiver<RefusedLinks>>,
        reached: Instant,
    }

    /// The owner's answer to a launch it took: [`Self::delivered`] once the
    /// application holds what the launch opens; dropped, the launch is
    /// refused to its caller, which then runs as an instance of its own.
    #[must_use = "a delivery dropped refuses its launch"]
    pub(crate) struct Delivery(oneshot::Sender<RefusedLinks>);

    impl Delivery {
        /// The application holds the launch: its caller hears it was taken,
        /// and the links of it the application does not open, `refused`.
        pub(crate) fn delivered(self, refused: RefusedLinks) {
            // A caller that stopped waiting (its process ended) hears
            // nothing; the launch is delivered all the same.
            let _ = self.0.send(refused);
        }
    }

    /// Hand what a launch the owner took opens to the application, and
    /// answer its caller as taken once the application holds it, with the
    /// links the application says it does not open, before its handler runs:
    /// a caller waits for no window and no navigation. `false` when the
    /// application holds as many opened launches as it keeps waiting (a
    /// handler in a modal loop while launches come): the launch is refused to
    /// its caller, which runs as an instance of its own, so it is neither lost
    /// nor opened twice. So is one the application cannot answer for.
    fn hand_on(app: &AppDelivery, opened_items: OpenedItems, delivery: Delivery) -> bool {
        let Some(refused) = app.refused_links(&opened_items) else {
            tracing::warn!(
                "the application could not say which links of a forwarded launch it opens; the \
                 launch is refused and runs as an instance of its own"
            );
            return false;
        };
        match app.try_opened(opened_items, move || delivery.delivered(refused)) {
            Ok(called) => {
                called.or_contain((), "a launch another instance forwarded");
                true
            }
            Err(refused) => {
                drop(refused);
                tracing::warn!(
                    "the application holds as many opened launches as it keeps waiting; a \
                     forwarded launch is refused and runs as an instance of its own"
                );
                false
            }
        }
    }

    /// Hand on a launch another instance forwarded ([`hand_on`]), as every
    /// host that keeps one instance does. A launch that opens nothing is the
    /// user starting the application again: answered first, it then asks the
    /// application to reopen while `shows_any` says no window is shown, as
    /// relaunching an application does on macOS (ADR-0254 §4). A launch that
    /// opens URLs or files asks no reopen of the host: the application's
    /// runner decides where they open, and opens or shows a window only for a
    /// URL it admits (ADR-0339), as it does for every host.
    pub(crate) fn hand_on_forwarded(
        app: &AppDelivery,
        opened_items: OpenedItems,
        delivery: Delivery,
        shows_any: impl FnOnce() -> bool,
    ) -> bool {
        let bare = opened_items.is_empty();
        let taken = hand_on(app, opened_items, delivery);
        if taken && bare && !shows_any() {
            app.reopen()
                .or_contain((), "a launch another instance forwarded");
        }
        taken
    }

    /// The launches waiting for the owner, and the way to wake it.
    pub(crate) struct Inbox<T: Send> {
        /// Each launch with its caller's answer. The owner takes and answers
        /// under this lock, and a caller that stops waiting withdraws under
        /// it, so a launch is either taken and answered or handed back.
        queue: CrossThreadMutex<VecDeque<Waiting<T>>>,
        /// The owner's wake, once the owner is attached.
        wake: CrossThreadMutex<Option<Arc<dyn OwnerWake>>>,
        /// How long a launch waits for the owner before it is handed back.
        hold: Duration,
        /// The runtime whose timer measures the hold: a transport may run
        /// its calls on an executor of its own, which has none.
        timers: tokio::runtime::Handle,
    }

    impl<T: Send> Inbox<T> {
        /// An inbox that hands a launch back after `hold`, measured on
        /// `timers`.
        pub(crate) fn new(hold: Duration, timers: tokio::runtime::Handle) -> Self {
            Self {
                queue: CrossThreadMutex::default(),
                wake: CrossThreadMutex::default(),
                hold,
                timers,
            }
        }

        /// Wake the owner through `wake` for each launch from now on, and
        /// for any that came before.
        pub(crate) fn attach(&self, wake: Arc<dyn OwnerWake>) {
            let replaced = self.wake.lock().replace(wake);
            // Dropped with the lock released: a wake's handle may own what
            // runs application code as it goes.
            drop(replaced);
            if !self.queue.lock().is_empty() {
                self.wake();
            }
        }

        /// Queue `launch`, which reached the instance at `reached`, and wake
        /// the owner, once it is attached; its caller waits on what this
        /// returns with [`Self::answer`]. The hold is measured from
        /// `reached`, so the time a transport spent reading the launch counts
        /// against it and the launch is handed back before its process stops
        /// waiting.
        ///
        /// # Errors
        ///
        /// [`LaunchRefusal::Full`] past [`MAX_WAITING`], [`LaunchRefusal::Ending`] once
        /// the owner's loop has ended: the launching process hears the
        /// refusal and runs as an instance of its own, so the launch is not
        /// lost.
        pub(crate) fn post(
            &self,
            launch: T,
            reached: Instant,
        ) -> Result<PostedLaunch, LaunchRefusal> {
            let (claim, claimed) = oneshot::channel();
            let refused = {
                let mut queue = self.queue.lock();
                if queue.len() >= MAX_WAITING {
                    Some(launch)
                } else {
                    queue.push_back((launch, claim));
                    None
                }
            };
            // Dropped and logged with the queue released: a launch's drop
            // and a subscriber are code the inbox does not own.
            if let Some(refused) = refused {
                drop(refused);
                tracing::warn!("the owner is not taking forwarded launches; one is refused");
                return Err(LaunchRefusal::Full);
            }
            if self.wake() {
                return Ok(PostedLaunch { claimed, reached });
            }
            // The owner's loop ended: what waits is never taken, and each
            // waiting caller hears it as its sender drops.
            let dropped = self.refuse_waiting();
            tracing::warn!(
                launches = dropped,
                "the running instance is ending; its waiting launches are refused"
            );
            Err(LaunchRefusal::Ending)
        }

        /// The oldest waiting launch, with the answer its caller now waits
        /// for past the hold. A launch whose caller stopped waiting (it was
        /// handed back and, if its process still runs, runs on its own) is
        /// not taken.
        ///
        /// One at a time: the owner hands each to the application before it
        /// takes the next, so a launch behind one whose handler blocks stays
        /// withdrawable by its hold, and a caller that gives up never sees
        /// its launch opened here as well.
        pub(crate) fn take_next(&self) -> Option<(T, Delivery)> {
            let mut queue = self.queue.lock();
            // Claimed under the lock a withdrawing caller takes: a oneshot's
            // send wakes only the caller's task, no application code.
            while let Some((launch, claim)) = queue.pop_front() {
                let (answer, heard) = oneshot::channel();
                if claim.send(heard).is_ok() {
                    return Some((launch, Delivery(answer)));
                }
            }
            None
        }

        /// Whether a launch waits for the owner.
        pub(crate) fn has_waiting(&self) -> bool {
            !self.queue.lock().is_empty()
        }

        /// Refuse every waiting launch to its caller: the owner ends without
        /// taking them. How many there were.
        pub(crate) fn refuse_waiting(&self) -> usize {
            let left = std::mem::take(&mut *self.queue.lock());
            let count = left.len();
            // Each caller hears the refusal as its sender drops, with the
            // queue released.
            drop(left);
            count
        }

        /// How many launches wait for the owner.
        #[cfg(test)]
        pub(crate) fn waiting(&self) -> usize {
            self.queue.lock().len()
        }

        /// Wait for the answer to the launch [`post`](Self::post) queued.
        /// The owner takes it within the inbox's hold, or it is withdrawn
        /// and refused, so its process runs on its own and the owner never
        /// takes it; once taken, the owner's answer is awaited, which comes
        /// once the application holds the launch or refuses it: taken, with
        /// the links of it the application does not open.
        ///
        /// # Errors
        ///
        /// Why the launch was refused: the owner ended before taking it, held
        /// it past the hold, or could not deliver it.
        pub(crate) async fn answer(
            &self,
            posted_launch: PostedLaunch,
        ) -> Result<RefusedLinks, &'static str> {
            const ENDED: &str = "the running instance ended before it took the launch";
            let PostedLaunch {
                mut claimed,
                reached,
            } = posted_launch;
            // What is left of the hold since the launch reached the instance:
            // nothing, once reading it took the whole hold.
            let hold = self.hold.saturating_sub(reached.elapsed());
            // The timer is made on its runtime, not on the transport's executor.
            let mut held = self
                .timers
                .spawn(async move { tokio::time::sleep(hold).await });
            // The claim first, so a launch taken as the hold ends counts as
            // taken.
            let claim = std::future::poll_fn(|ctx| {
                if let Poll::Ready(claim) = Pin::new(&mut claimed).poll(ctx) {
                    return Poll::Ready(Some(claim));
                }
                Pin::new(&mut held).poll(ctx).map(|_| None)
            })
            .await;
            held.abort();
            let claim = match claim {
                Some(claim) => claim.map_err(|_| ENDED)?,
                None => self.withdraw(claimed)?,
            };
            claim
                .await
                .map_err(|_| "the running instance could not deliver the launch")
        }

        /// Withdraw a launch held past the hold, unless the owner took it
        /// just now: then the owner's answer to it.
        fn withdraw(
            &self,
            mut claimed: oneshot::Receiver<oneshot::Receiver<RefusedLinks>>,
        ) -> Result<oneshot::Receiver<RefusedLinks>, &'static str> {
            let claim = {
                let mut queue = self.queue.lock();
                let claim = claimed.try_recv();
                // Closing the claim withdraws the launch: `take` skips it,
                // and it leaves the queue now.
                drop(claimed);
                let (kept, withdrawn): (VecDeque<_>, VecDeque<_>) = std::mem::take(&mut *queue)
                    .into_iter()
                    .partition(|(_, waiting)| !waiting.is_closed());
                *queue = kept;
                drop(queue);
                // A withdrawn launch is dropped with the queue released.
                drop(withdrawn);
                claim
            };
            match claim {
                Ok(claim) => Ok(claim),
                Err(oneshot::error::TryRecvError::Closed) => {
                    Err("the running instance ended before it took the launch")
                }
                Err(oneshot::error::TryRecvError::Empty) => {
                    Err("the running instance did not take the launch in time")
                }
            }
        }

        /// Wake the owner, once it is attached: `false` when its loop no
        /// longer takes work.
        fn wake(&self) -> bool {
            let wake = self.wake.lock().clone();
            // Woken with the lock released: waking may run application code
            // (the last handle of an owner signal drops its callback).
            wake.is_none_or(|wake| wake.wake())
        }
    }

    #[cfg(test)]
    mod tests {
        use std::rc::Rc;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
        use std::time::{Duration, Instant};

        use crate::RefusedLinks;

        use super::{Delivery, Inbox, LaunchRefusal, MAX_WAITING, OwnerWake, PostedLaunch};

        /// A runtime whose timer measures an inbox's hold.
        fn timers() -> tokio::runtime::Runtime {
            tokio::runtime::Builder::new_current_thread()
                .enable_time()
                .build()
                .expect("a runtime")
        }

        /// An owner that counts its wakes and stops taking work when told.
        #[derive(Default)]
        struct Owner {
            wakes: AtomicUsize,
            ended: AtomicBool,
        }

        impl OwnerWake for Owner {
            fn wake(&self) -> bool {
                self.wakes.fetch_add(1, Ordering::SeqCst);
                !self.ended.load(Ordering::SeqCst)
            }
        }

        /// At most sixteen launches wait for an owner that takes none; the
        /// next is refused, and the ones taken and delivered are answered.
        #[test]
        fn launches_waiting_for_the_owner_are_bounded() {
            let runtime = timers();
            let inbox = Inbox::new(Duration::from_secs(15), runtime.handle().clone());
            let posted_launches: Vec<PostedLaunch> = (0..MAX_WAITING)
                .map(|at| inbox.post(at, Instant::now()).expect("room to wait"))
                .collect();
            assert_eq!(
                inbox.post(MAX_WAITING, Instant::now()).err(),
                Some(LaunchRefusal::Full),
                "past the bound"
            );
            let taken: Vec<(usize, Delivery)> = std::iter::from_fn(|| inbox.take_next()).collect();
            assert_eq!(
                taken
                    .iter()
                    .map(|(launch, _)| *launch)
                    .collect::<Vec<usize>>(),
                (0..MAX_WAITING).collect::<Vec<usize>>()
            );
            for (_, delivery) in taken {
                delivery.delivered(RefusedLinks::default());
            }
            for posted_launch in posted_launches {
                assert_eq!(
                    runtime.block_on(inbox.answer(posted_launch)),
                    Ok(RefusedLinks::default()),
                    "each caller hears its launch was taken"
                );
            }
            assert!(inbox.post(0, Instant::now()).is_ok(), "room again");
        }

        /// A launch the owner does not take within the hold is handed back:
        /// its caller hears a refusal, runs on its own, and the owner never
        /// takes it too. One taken in time is answered.
        #[test]
        fn a_launch_held_past_the_hold_is_handed_back_once() {
            let runtime = timers();
            let inbox = Inbox::new(Duration::from_millis(20), runtime.handle().clone());
            let posted_launch = inbox.post("flui:a", Instant::now()).expect("room to wait");
            let handed_back = runtime.block_on(inbox.answer(posted_launch));
            assert!(handed_back.is_err(), "the caller hears the refusal");
            assert!(
                inbox.take_next().is_none(),
                "a launch handed back is not delivered as well"
            );
            assert_eq!(inbox.waiting(), 0, "nor kept waiting");

            let posted_launch = inbox.post("flui:b", Instant::now()).expect("room to wait");
            let (launch, delivery) = inbox.take_next().expect("the one launch is taken");
            assert_eq!(launch, "flui:b");
            delivery.delivered(RefusedLinks::default());
            assert_eq!(
                runtime.block_on(inbox.answer(posted_launch)),
                Ok(RefusedLinks::default())
            );
        }

        /// The hold is measured from when the launch reached the instance,
        /// not from when it was posted: a launch whose reading took the whole
        /// hold is handed back at once, so its process, whose wait began
        /// when it connected, hears the refusal before it stops waiting and
        /// the owner never takes it too.
        #[test]
        fn the_hold_counts_from_when_the_launch_reached_the_instance() {
            let runtime = timers();
            let hold = Duration::from_secs(10);
            let inbox = Inbox::new(hold, runtime.handle().clone());
            let reached = Instant::now()
                .checked_sub(hold)
                .expect("the monotonic clock reaches back ten seconds");
            let posted_launch = inbox.post("flui:slow", reached).expect("room to wait");
            let answered = runtime.block_on(async {
                tokio::time::timeout(Duration::from_secs(1), inbox.answer(posted_launch)).await
            });
            assert!(
                answered.is_ok_and(|answered| answered.is_err()),
                "handed back without waiting another hold"
            );
            assert!(
                inbox.take_next().is_none(),
                "a launch handed back is not delivered as well"
            );
        }

        /// A launch the owner took is answered by the owner, not by the hold:
        /// as taken once the application holds it, even past the hold, and
        /// refused when the owner cannot hand it on (the application's queue
        /// is full), so its process runs on its own and the launch is not
        /// lost.
        #[test]
        fn a_taken_launch_is_answered_by_its_delivery() {
            let runtime = timers();
            let inbox = Arc::new(Inbox::new(
                Duration::from_millis(20),
                runtime.handle().clone(),
            ));
            let posted_launch = inbox
                .post("flui:held", Instant::now())
                .expect("room to wait");
            let (_, delivery) = inbox.take_next().expect("the one launch is taken");
            let answering = runtime.spawn({
                let inbox = Arc::clone(&inbox);
                async move { inbox.answer(posted_launch).await }
            });
            runtime.block_on(async { tokio::time::sleep(Duration::from_millis(80)).await });
            assert!(
                !answering.is_finished(),
                "a taken launch waits for its delivery past the hold"
            );
            delivery.delivered(RefusedLinks::default());
            assert_eq!(
                runtime.block_on(answering).expect("the answer ran"),
                Ok(RefusedLinks::default())
            );

            let posted_launch = inbox
                .post("flui:undelivered", Instant::now())
                .expect("room to wait");
            drop(inbox.take_next());
            assert_eq!(
                runtime.block_on(inbox.answer(posted_launch)),
                Err("the running instance could not deliver the launch"),
                "a launch the owner could not deliver is refused to its caller"
            );
        }

        /// A launch waiting behind one the owner took is not claimed with
        /// it: while the application handles the first past the hold, the
        /// second is handed back to its caller, which runs on its own, and
        /// the owner does not take it afterwards.
        #[test]
        fn a_launch_behind_a_taken_one_is_still_handed_back() {
            let runtime = timers();
            let inbox = Inbox::new(Duration::from_millis(20), runtime.handle().clone());
            let first = inbox
                .post("flui:first", Instant::now())
                .expect("room to wait");
            let second = inbox
                .post("flui:second", Instant::now())
                .expect("room to wait");
            let (launch, delivery) = inbox.take_next().expect("the first launch is taken");
            assert_eq!(launch, "flui:first");
            assert_eq!(
                runtime.block_on(inbox.answer(second)),
                Err("the running instance did not take the launch in time"),
                "the launch behind is handed back while the first is handled"
            );
            delivery.delivered(RefusedLinks::default());
            assert_eq!(
                runtime.block_on(inbox.answer(first)),
                Ok(RefusedLinks::default())
            );
            assert!(
                inbox.take_next().is_none(),
                "a launch handed back is not delivered as well"
            );
        }

        /// A launch that came before the owner attached wakes it as it
        /// attaches; each later one wakes it as it comes. Once the owner's
        /// loop ends, a launch is refused, and so is every one still
        /// waiting, each to its own caller.
        #[test]
        fn the_owner_is_woken_once_attached_and_refuses_once_ended() {
            let runtime = timers();
            let inbox = Inbox::new(Duration::from_secs(15), runtime.handle().clone());
            let mut early = inbox.post(1, Instant::now()).expect("room to wait");
            let owner = Arc::new(Owner::default());
            inbox.attach(Arc::clone(&owner) as Arc<dyn OwnerWake>);
            assert_eq!(
                owner.wakes.load(Ordering::SeqCst),
                1,
                "woken for the early launch"
            );

            let mut waiting = inbox.post(2, Instant::now()).expect("room to wait");
            assert_eq!(owner.wakes.load(Ordering::SeqCst), 2, "woken for the next");

            owner.ended.store(true, Ordering::SeqCst);
            assert_eq!(
                inbox.post(3, Instant::now()).err(),
                Some(LaunchRefusal::Ending)
            );
            assert_eq!(
                inbox.waiting(),
                0,
                "nothing is left waiting for an ended owner"
            );
            for answer in [&mut early, &mut waiting] {
                assert_eq!(
                    answer.claimed.try_recv().err(),
                    Some(tokio::sync::oneshot::error::TryRecvError::Closed),
                    "each waiting caller hears the refusal"
                );
            }
        }

        /// A later launch that opens nothing is the user starting the
        /// application again: it asks for a reopen while no window shows,
        /// after its caller is answered. One that opens a URL or a file
        /// reaches the application's `opened` and asks the host for no
        /// reopen, shown window or not: the runner opens or shows the window
        /// a URL it admits goes to (`flui-app`'s
        /// `a_link_shows_the_hidden_window_it_opens_in`), and nothing for one
        /// it refuses.
        #[test]
        fn only_a_launch_that_opens_nothing_asks_for_a_reopen() {
            use flui_platform::{Launch, OpenTarget, OpenedFile, OpenedItems};

            use crate::owner::app_delivery::testing::{AppCall, AppLog, bound};

            let link = {
                OpenedItems::bounded(
                    ["notes:///note/3".to_owned()],
                    [],
                    OpenTarget::Application,
                    Launch::Running,
                )
                .0
            };
            let file = {
                OpenedItems::bounded(
                    [],
                    [OpenedFile::new("/a.note")],
                    OpenTarget::Application,
                    Launch::Running,
                )
                .0
            };
            let bare = OpenedItems::bounded([], [], OpenTarget::Application, Launch::Running).0;
            let cases = [
                ("a bare launch, no window shown", bare.clone(), false, 1),
                ("a bare launch, a window shown", bare, true, 0),
                ("a link, no window shown", link.clone(), false, 0),
                ("a link, a window shown", link, true, 0),
                ("a file, no window shown", file, false, 0),
            ];
            let runtime = timers();
            for (case, opened, shown, reopens) in cases {
                let opens = usize::from(!opened.is_empty());
                let log = AppLog::new();
                let run = bound(Rc::clone(&log) as Rc<dyn crate::platform::AppHandler>);
                let inbox = Inbox::new(Duration::from_secs(15), runtime.handle().clone());
                let posted_launch = inbox.post("launch", Instant::now()).expect("room to wait");
                let (_, delivery) = inbox.take_next().expect("the launch is taken");
                assert!(
                    super::hand_on_forwarded(&run.delivery, opened, delivery, || shown),
                    "{case}: the application takes the launch"
                );
                assert_eq!(
                    runtime.block_on(inbox.answer(posted_launch)),
                    Ok(RefusedLinks::default()),
                    "{case}: its caller is answered as taken"
                );
                assert_eq!(log.count(AppCall::Reopen), reopens, "{case}: reopens");
                assert_eq!(
                    log.calls()
                        .iter()
                        .filter(|call| matches!(call, AppCall::Opened { .. }))
                        .count(),
                    opens,
                    "{case}: what it opens reaches the application"
                );
            }
        }

        /// A launch's caller hears which of its links the application does
        /// not open as the launch is answered, also while the application is
        /// inside another handler, where the launch itself waits its turn.
        /// A launch the application cannot answer for, one whose question
        /// panicked among them, is handed back and not opened here.
        #[test]
        fn a_launch_is_answered_with_the_links_the_application_refuses() {
            use std::cell::{Cell, RefCell};

            use flui_platform::{Launch, OpenTarget, OpenedItems, SystemNotice};

            use crate::owner::app_delivery::testing::{AppCall, AppLog, bound};

            let opened = || {
                OpenedItems::bounded(
                    ["other:x".to_owned(), "notes:///note/3".to_owned()],
                    [],
                    OpenTarget::Application,
                    Launch::Running,
                )
                .0
            };
            let refused = || RefusedLinks::new(["undeclared scheme"]);
            #[derive(Clone, Copy, PartialEq)]
            enum Answers {
                Refusing,
                NotKnowing,
                Panicking,
            }
            for (case, answers, nested) in [
                ("asked between handlers", Answers::Refusing, false),
                ("asked inside a handler", Answers::Refusing, true),
                ("an application that cannot say", Answers::NotKnowing, false),
                ("a question that panics", Answers::Panicking, false),
            ] {
                let taken = answers == Answers::Refusing;
                let runtime = timers();
                let log = AppLog::new();
                log.answer_refused_links_with(move |opened_items| {
                    assert_eq!(
                        opened_items.urls.len(),
                        2,
                        "the whole launch is asked about"
                    );
                    match answers {
                        Answers::Refusing => Some(refused()),
                        Answers::NotKnowing => None,
                        Answers::Panicking => panic!("the application's answer"),
                    }
                });
                let run = Rc::new(bound(Rc::clone(&log) as Rc<dyn crate::platform::AppHandler>));
                let inbox = Inbox::new(Duration::from_secs(15), runtime.handle().clone());
                let posted_launch = inbox.post("launch", Instant::now()).expect("room to wait");
                let (_, delivery) = inbox.take_next().expect("the launch is taken");
                let hand_on = {
                    let inside = Rc::downgrade(&run);
                    let (waiting, ran) = (RefCell::new(Some(delivery)), Cell::new(None));
                    let hand_on = Rc::new((waiting, ran));
                    let shared = Rc::clone(&hand_on);
                    let hand = move || {
                        if let Some(delivery) = shared.0.take() {
                            let run = inside.upgrade().expect("the run lives");
                            shared.1.set(Some(super::hand_on_forwarded(
                                &run.delivery,
                                opened(),
                                delivery,
                                || true,
                            )));
                        }
                    };
                    if nested {
                        log.react(move |call, _| {
                            if matches!(call, AppCall::Notice(_)) {
                                hand();
                            }
                        });
                        run.delivery.host_notice(SystemNotice::Wake).or_resume(());
                    } else {
                        hand();
                    }
                    hand_on.1.get()
                };
                assert_eq!(hand_on, Some(taken), "{case}: taken");
                let answer = runtime.block_on(inbox.answer(posted_launch));
                assert_eq!(
                    answer.ok(),
                    taken.then(refused),
                    "{case}: its caller's answer"
                );
                let heard = log.opens();
                assert_eq!(
                    heard,
                    if taken { vec![opened()] } else { Vec::new() },
                    "{case}: the application hears the whole launch, or none of it"
                );
            }
        }
    }
}
