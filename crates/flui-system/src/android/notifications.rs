//! Asking the user for notifications on Android: a request of the Activity's,
//! as a picker is, whose answer the runtime's lane then reads.
//!
//! Android 13 and later ask once or twice and then answer by themselves, and
//! no call says whether they still would; what the application keeps of it is
//! the lane's side (`java::notify`).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use flui_platform::capability::{
    Abandoned, Activity, CompletionSource, IntentFrame, ProviderContext,
    REQUEST_PERMISSIONS_NOT_ASKED, Resolver, ResultCode, ResultKey, ResultRefused, ResultRequest,
};
use flui_platform::{Unsupported, UnsupportedReason};

use super::UNNAMED_FAILURE;
use crate::lane::MAX_WAITING;
use crate::notifications::lane::LaneNotifications;
use crate::notifications::{
    Notification, NotificationBackend, NotificationChange, NotificationError, NotificationId,
    PermissionAnswer,
};

/// What a question to the user waits for its answer under.
const QUESTION: ResultKey = match ResultKey::try_new("flui-system.notifications") {
    Ok(key) => key,
    Err(_) => panic!("the key is printable and short"),
};

/// The question as an `Intent`.
pub(crate) trait PermissionQuestion: 'static {
    /// Fill the lent `Intent` with the request for the permission; `false`
    /// where there is nothing to ask: the user granted it, or this Android
    /// has no such permission.
    fn fill(&self, frame: IntentFrame) -> bool;
}

/// The runtime's question to the user: Android has room for one, and answers
/// a second one at once as if nobody had been asked.
#[derive(Default)]
pub(crate) struct OpenQuestion {
    /// Who waits for the open question's answer; `None` while none is open.
    waiting: RefCell<Option<Vec<Resolver<PermissionAnswer>>>>,
    /// Whether an answer to an earlier process's question was looked for.
    claimed: Cell<bool>,
}

/// Android's notifications: posted, withdrawn and read in the lane, asked for
/// through the Activity.
pub(crate) struct AndroidNotifications<Q> {
    lane: Rc<LaneNotifications>,
    activity: Activity,
    completions: CompletionSource,
    open: Rc<OpenQuestion>,
    question: Q,
}

impl<Q> AndroidNotifications<Q> {
    /// The notifications of the runtime acquiring in `ctx`, whose question is
    /// `open`. The first of a runtime hears what the user said to a question
    /// whose process ended.
    pub(crate) fn new(
        ctx: &ProviderContext<'_>,
        lane: LaneNotifications,
        activity: Activity,
        question: Q,
    ) -> Self {
        let this = Self {
            lane: Rc::new(lane),
            activity,
            completions: ctx.completions().clone(),
            open: ctx.runtime_local::<OpenQuestion>(),
            question,
        };
        if !this.open.claimed.replace(true)
            && let Ok(earlier) = this.activity.reattach(&this.completions, QUESTION)
        {
            this.wait_for(earlier, Vec::new());
        }
        this
    }

    /// The question is open until `request` is answered: who asks meanwhile
    /// waits with `waiting`.
    fn wait_for(&self, request: ResultRequest, waiting: Vec<Resolver<PermissionAnswer>>) {
        self.open.waiting.replace(Some(waiting));
        let (lane, open) = (Rc::clone(&self.lane), Rc::clone(&self.open));
        let completions = self.completions.clone();
        heard(request, move |outcome| {
            let mut waiting = open.waiting.take().unwrap_or_default();
            if waiting.is_empty() {
                // The process that asked is gone: what the user said is
                // recorded all the same.
                waiting.push(completions.pending().1);
            }
            for answer in waiting {
                match outcome {
                    // The host dropped the request: the callers hear the same.
                    Err(_) => {}
                    Ok(Err(refused)) => {
                        let _ = answer.resolve(Err(refusal(refused)));
                    }
                    // Another question of the Activity's was open.
                    Ok(Ok(REQUEST_PERMISSIONS_NOT_ASKED)) => lane.permission(answer),
                    // The answer is what the system says now, not what the
                    // dialog said: the user may have turned the application
                    // off elsewhere.
                    Ok(Ok(_)) => lane.ask(answer),
                }
            }
        });
    }
}

/// Hand `then` the code `request` is answered with, its ticket held until
/// then.
fn heard(
    request: ResultRequest,
    then: impl FnOnce(Result<Result<ResultCode, ResultRefused>, Abandoned>) + 'static,
) {
    let (ticket, answered) = request.into_parts();
    let mut waiting = Some((ticket, then));
    answered.on_complete(move |outcome| {
        if let Some((_ticket, then)) = waiting.take() {
            then(outcome.map(|answered| answered.map(|result| result.code())));
        }
    });
}

fn refusal(refused: ResultRefused) -> NotificationError {
    match refused {
        ResultRefused::TooManyOpen
        | ResultRefused::TokensExhausted
        | ResultRefused::ActivityEnded => Unsupported::new(UnsupportedReason::Unavailable).into(),
        _ => NotificationError::Failed(UNNAMED_FAILURE),
    }
}

impl<Q: PermissionQuestion> NotificationBackend for AndroidNotifications<Q> {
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
        let waiting = self.open.waiting.borrow().as_ref().map(Vec::len);
        if waiting.is_some_and(|waiting| waiting >= MAX_WAITING) {
            let _ = answer.resolve(Err(refusal(ResultRefused::TooManyOpen)));
            return;
        }
        if let Some(waiting) = &mut *self.open.waiting.borrow_mut() {
            waiting.push(answer);
            return;
        }
        let launched = self
            .activity
            .launch_for_result(&self.completions, QUESTION, |frame| {
                self.question.fill(frame)
            });
        let request = match launched {
            Ok(request) => request,
            Err(ResultRefused::IntentNotMade) => return self.lane.permission(answer),
            Err(refused) => {
                // The owner retiring first leaves nothing waiting.
                let _ = answer.resolve(Err(refusal(refused)));
                return;
            }
        };
        self.wait_for(request, vec![answer]);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;
    use std::sync::Arc;

    use flui_foundation::sync::CrossThreadMutex;
    use flui_platform::capability::{
        ActivityBridge, IntentFrame, REQUEST_PERMISSIONS_NOT_ASKED, ResultCode, ResultRefused,
    };
    use flui_platform::{Unsupported, UnsupportedReason};

    use super::{AndroidNotifications, PermissionQuestion, QUESTION};
    use crate::lane::MAX_WAITING;
    use crate::notifications::lane::{LaneNotifications, NotificationCentre, blocking};
    use crate::notifications::{
        Notification, NotificationBackend as _, NotificationChange, NotificationId,
        NotificationPermission, PermissionAnswer,
    };
    use crate::off_owner::OffOwner;
    use crate::testing::android::{ScriptedActivity, TestOwner, key_of, reach_activity};

    /// What the system says before and after the user was asked.
    #[derive(Clone)]
    struct Said {
        now: NotificationPermission,
        asked: NotificationPermission,
        calls: Arc<CrossThreadMutex<Vec<&'static str>>>,
    }

    impl NotificationCentre for Said {
        async fn post(&self, _: &NotificationId, _: Notification) -> NotificationChange {
            Ok(())
        }

        async fn withdraw(&self, _: &NotificationId) -> NotificationChange {
            Ok(())
        }

        async fn permission(&self) -> PermissionAnswer {
            self.calls.lock().push("permission");
            Ok(self.now)
        }

        async fn ask(&self) -> PermissionAnswer {
            self.calls.lock().push("ask");
            Ok(self.asked)
        }
    }

    /// A question there is something to ask of, while it holds `true`.
    struct Open(Rc<Cell<bool>>);

    impl PermissionQuestion for Open {
        fn fill(&self, _: IntentFrame) -> bool {
            self.0.get()
        }
    }

    /// The user is asked by the Activity, and the answer is what the system
    /// says after it; where there is nothing to ask it is what the system says
    /// now, and a question that could not be asked is no answer of the user's.
    #[test]
    fn the_user_is_asked_once_there_is_something_to_ask() {
        let owner = TestOwner::new();
        let stand_in = Rc::new(ScriptedActivity::new());
        owner.offer_activity(Rc::clone(&stand_in) as Rc<dyn ActivityBridge>);
        let said = Said {
            now: NotificationPermission::NotAsked,
            asked: NotificationPermission::Granted,
            calls: Arc::default(),
        };
        let centre = said.clone();
        let open = Rc::new(Cell::new(true));
        let ctx = owner.ctx(None);
        let lane =
            LaneNotifications::new(&ctx, blocking(OffOwner::default(), move || centre.clone()));
        let question = Open(Rc::clone(&open));
        let notifications = AndroidNotifications::new(&ctx, lane, reach_activity(&owner), question);
        let ask = || {
            let (asked, answer) = owner.completions().pending();
            notifications.ask(answer);
            asked
        };

        let asked = ask();
        assert_eq!(stand_in.key(0).key(), QUESTION);
        owner.turn();
        assert!(said.calls.lock().is_empty(), "the dialog is up");
        assert!(!stand_in.is_cancelled(0), "the request is held");
        let id = NotificationId::try_new("chat").expect("a short name");
        let (withdrawn, answer) = owner.completions().pending();
        notifications.withdraw(id, answer);
        assert_eq!(owner.settle(withdrawn), Ok(Ok(())), "the dialog is up");
        assert!(!stand_in.is_cancelled(0), "and stays so");
        let again = ask();
        assert_eq!(stand_in.taken(), 1, "one dialog answers both");
        stand_in.answer(0, ResultCode::Canceled, false);
        for asked in [asked, again] {
            assert_eq!(owner.settle(asked), Ok(Ok(NotificationPermission::Granted)));
        }
        assert_eq!(said.calls.lock().split_off(0), ["ask", "ask"]);

        let asked = ask();
        stand_in.answer(1, REQUEST_PERMISSIONS_NOT_ASKED, false);
        assert_eq!(owner.settle(asked), Ok(Ok(said.now)));
        assert_eq!(
            said.calls.lock().split_off(0),
            ["permission"],
            "a dropped question is no answer of the user's"
        );

        let unavailable = Err(Unsupported::new(UnsupportedReason::Unavailable).into());
        let asked = ask();
        stand_in.end(2, ResultRefused::ActivityEnded);
        assert_eq!(owner.settle(asked), Ok(unavailable));
        stand_in.refuse_next(ResultRefused::TooManyOpen);
        assert_eq!(owner.settle(ask()), Ok(unavailable));
        assert!(said.calls.lock().is_empty(), "nobody was asked");

        open.set(false);
        assert_eq!(owner.settle(ask()), Ok(Ok(said.now)));
        assert_eq!(stand_in.taken(), 3, "no dialog");
        assert_eq!(*said.calls.lock(), ["permission"]);
    }

    /// What the user said to a question whose process ended is recorded as
    /// the next one's first notifications are acquired, once, and who asks
    /// before it is heard waits for it; a question Android dropped then is
    /// not recorded.
    #[test]
    fn an_answer_to_an_earlier_process_is_heard() {
        for (code, asks) in [
            (ResultCode::Canceled, "ask"),
            (REQUEST_PERMISSIONS_NOT_ASKED, "permission"),
        ] {
            for somebody_asks in [false, true] {
                let owner = TestOwner::new();
                let stand_in = Rc::new(ScriptedActivity::new());
                owner.offer_activity(Rc::clone(&stand_in) as Rc<dyn ActivityBridge>);
                stand_in.earlier_answer(key_of("flui-system-test.activity", QUESTION), code, false);
                let said = Said {
                    now: NotificationPermission::Denied,
                    asked: NotificationPermission::Denied,
                    calls: Arc::default(),
                };
                let ctx = owner.ctx(None);
                let open = Rc::new(Cell::new(true));
                let acquire = || {
                    let centre = said.clone();
                    let start = blocking(OffOwner::default(), move || centre.clone());
                    let lane = LaneNotifications::new(&ctx, start);
                    let question = Open(Rc::clone(&open));
                    AndroidNotifications::new(&ctx, lane, reach_activity(&owner), question)
                };
                let first = acquire();
                let (asked, answer) = owner.completions().pending();
                if somebody_asks {
                    first.ask(answer);
                    assert_eq!(owner.settle(asked), Ok(Ok(NotificationPermission::Denied)));
                } else {
                    owner.turn_until(|| !said.calls.lock().is_empty());
                }
                assert_eq!(*said.calls.lock(), [asks], "{code:?}");
                assert_eq!(stand_in.taken(), 0, "no second dialog");
                let _second = acquire();
                assert_eq!(stand_in.reattachments(), 1);
            }
        }
    }

    /// The callers of one dialog are bounded; one past the bound hears so at
    /// once.
    #[test]
    fn a_caller_past_the_bound_is_refused() {
        let owner = TestOwner::new();
        let stand_in = Rc::new(ScriptedActivity::new());
        owner.offer_activity(Rc::clone(&stand_in) as Rc<dyn ActivityBridge>);
        let said = Said {
            now: NotificationPermission::NotAsked,
            asked: NotificationPermission::Granted,
            calls: Arc::default(),
        };
        let ctx = owner.ctx(None);
        let start = blocking(OffOwner::default(), move || said.clone());
        let notifications = AndroidNotifications::new(
            &ctx,
            LaneNotifications::new(&ctx, start),
            reach_activity(&owner),
            Open(Rc::new(Cell::new(true))),
        );
        let ask = || {
            let (asked, answer) = owner.completions().pending();
            notifications.ask(answer);
            asked
        };
        let waiting: Vec<_> = (0..MAX_WAITING).map(|_| ask()).collect();
        assert_eq!(
            owner.settle(ask()),
            Ok(Err(Unsupported::new(UnsupportedReason::Unavailable).into()))
        );
        stand_in.answer(0, ResultCode::Ok, false);
        for asked in waiting {
            assert_eq!(owner.settle(asked), Ok(Ok(NotificationPermission::Granted)));
        }
    }
}
