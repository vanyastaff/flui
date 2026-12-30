//! [`ScriptedActivity`]: the Android Activity a test plays to the providers
//! that start activities and hear what they answer.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::ffi::c_void;
use std::fmt;
use std::ptr::NonNull;
use std::rc::Rc;

use crate::capability::{
    ActivityBridge, CapabilityId, CompletionSource, DataRefused, IntentFrame, JniFrame,
    MAX_OPEN_REQUESTS, MAX_OPEN_REQUESTS_PER_CAPABILITY, MainThreadRefused, PostedWork, RequestKey,
    Resolver, ResultCode, ResultIntent, ResultIntentHold, ResultMint, ResultOutcome, ResultRefused,
    ResultRequest, ResultTicketHold, ResultToken, ResultTokenMint,
};

/// An Android Activity played by a test: it takes a provider's requests and
/// answers each as the test says, on any host.
///
/// Cloning shares the one Activity, which the test keeps while a host offers
/// it. Requests are named by the order they were taken in, from 0. The rules
/// are the Android host's: a completion settles at an owner turn and once; a
/// request whose ticket is let go ends as [`ResultRefused::Cancelled`]; a
/// capability holds at most [`MAX_OPEN_REQUESTS_PER_CAPABILITY`] requests, and
/// the Activity [`MAX_OPEN_REQUESTS`]; the answer to a request of an Activity
/// that ended waits for a reattachment under its key.
///
/// There is no Java behind it. The frames it lends point at nothing, so a
/// provider's JNI calls are compiled for Android alone, or stand behind a seam
/// the test fills; [`Activity::with_java`](crate::capability::Activity::with_java)
/// answers `None`.
#[derive(Clone, Default)]
pub struct ScriptedActivity(Rc<Script>);

#[derive(Default)]
struct Script {
    tokens: ResultTokenMint,
    mint: RefCell<Option<ResultMint>>,
    /// The Activity ended and no host offered the next one yet.
    ended: Cell<bool>,
    taken: RefCell<Vec<Taken>>,
    /// Reattachments whose answer is still to come, oldest first.
    waiting: RefCell<Vec<Open>>,
    /// Answers to requests of earlier Activities, oldest first.
    earlier: RefCell<VecDeque<Earlier>>,
    held: RefCell<Vec<Held>>,
    refuse_next: Cell<Option<ResultRefused>>,
    post_refusals: RefCell<VecDeque<MainThreadRefused>>,
    intents_read: Cell<usize>,
    reattachments: Cell<usize>,
    posts: Cell<usize>,
}

/// A completion the test has not settled.
struct Open {
    capability: CapabilityId,
    key: RequestKey,
    token: ResultToken,
    answer: Resolver<ResultOutcome>,
    ticket: ResultTicketHold,
}

/// One request a provider launched.
struct Taken {
    key: RequestKey,
    stage: Stage,
}

enum Stage {
    /// The provider waits for the answer.
    Open(Open),
    /// Its Activity ended first: the answer is still to come.
    Outlived,
    /// Answered, or ended by the test.
    Ended,
    /// The provider let its ticket go.
    Cancelled,
}

struct Earlier {
    key: RequestKey,
    code: ResultCode,
    carries_intent: bool,
}

/// An answer's `Intent` nobody took yet.
struct Held {
    capability: CapabilityId,
    token: ResultToken,
    hold: ResultIntentHold,
}

/// A frame that lends nothing.
fn empty_frame() -> JniFrame {
    let nothing = NonNull::<c_void>::dangling();
    JniFrame::new(nothing, nothing, nothing)
}

/// Settle `answer`. An owner that retired first leaves nobody to hear it.
fn settle(answer: Resolver<ResultOutcome>, outcome: ResultOutcome) {
    let _retired = answer.resolve(outcome);
}

impl ScriptedActivity {
    /// An Activity no provider has asked anything.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Refuse the next launch with `refused`.
    pub fn refuse_next(&self, refused: ResultRefused) {
        self.0.refuse_next.set(Some(refused));
    }

    /// The answer `code`, with an `Intent` when `carries_intent`, to a request
    /// an earlier Activity took under `key`: it reaches the oldest
    /// reattachment waiting under `key`, or waits for the next.
    pub fn earlier_answer(&self, key: RequestKey, code: ResultCode, carries_intent: bool) {
        self.0.answer_earlier(Earlier {
            key,
            code,
            carries_intent,
        });
    }

    /// How many requests were taken.
    #[must_use]
    pub fn taken(&self) -> usize {
        self.0.taken.borrow().len()
    }

    /// The key request `index` was taken under.
    ///
    /// # Panics
    ///
    /// When fewer requests were taken.
    #[must_use]
    pub fn key(&self, index: usize) -> RequestKey {
        self.0.taken.borrow()[index].key
    }

    /// Whether the provider let request `index`'s ticket go before its answer.
    ///
    /// # Panics
    ///
    /// When fewer requests were taken.
    #[must_use]
    pub fn is_cancelled(&self, index: usize) -> bool {
        self.0.sweep();
        matches!(self.0.taken.borrow()[index].stage, Stage::Cancelled)
    }

    /// The activity request `index` started finishes with `code`, and an
    /// `Intent` when `carries_intent`. If the Activity that took the request
    /// has ended since, this is an
    /// [`earlier_answer`](Self::earlier_answer).
    ///
    /// # Panics
    ///
    /// When request `index` is cancelled, or ended before.
    #[track_caller]
    pub fn answer(&self, index: usize, code: ResultCode, carries_intent: bool) {
        self.0.sweep();
        let (key, stage) = self.0.end(index);
        match stage {
            Stage::Open(open) => {
                let outcome = Ok(self
                    .0
                    .result(&open.capability, open.token, code, carries_intent));
                settle(open.answer, outcome);
            }
            Stage::Outlived => self.earlier_answer(key, code, carries_intent),
            Stage::Ended | Stage::Cancelled => {
                panic!("request {index} under {key:?} is over: it has no answer to give")
            }
        }
    }

    /// Request `index` ends without an answer, as `refused` says.
    ///
    /// # Panics
    ///
    /// When request `index` no longer waits in this Activity.
    #[track_caller]
    pub fn end(&self, index: usize, refused: ResultRefused) {
        self.0.sweep();
        let (key, stage) = self.0.end(index);
        let Stage::Open(open) = stage else {
            panic!("request {index} under {key:?} is over: it cannot end again");
        };
        settle(open.answer, Err(refused));
    }

    /// The Activity ends, as Android ends one it replaces: each open request
    /// ends as [`ResultRefused::ActivityEnded`] and each later one is refused
    /// with it, the answers nobody took go, and those still to come reach the
    /// next Activity. The next is this one offered to a host again.
    pub fn finish(&self) {
        self.0.finish();
    }

    /// How many answer `Intent`s a provider read.
    #[must_use]
    pub fn intents_read(&self) -> usize {
        self.0.intents_read.get()
    }

    /// How many answer `Intent`s a provider still holds unread.
    #[must_use]
    pub fn intents_held(&self) -> usize {
        self.0.sweep();
        self.0.held.borrow().len()
    }

    /// How many times a provider reattached, answered or not.
    #[must_use]
    pub fn reattachments(&self) -> usize {
        self.0.reattachments.get()
    }

    /// The next posts of work are refused with `refusals`, in order.
    pub fn refuse_posts(&self, refusals: &[MainThreadRefused]) {
        self.0
            .post_refusals
            .borrow_mut()
            .extend(refusals.iter().copied());
    }

    /// How many pieces of work a provider posted to the main thread.
    #[must_use]
    pub fn posts(&self) -> usize {
        self.0.posts.get()
    }
}

impl fmt::Debug for ScriptedActivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ScriptedActivity")
            .field("taken", &self.taken())
            .field("ended", &self.0.ended.get())
            .finish_non_exhaustive()
    }
}

impl Script {
    fn mint(&self) -> ResultMint {
        self.mint
            .borrow()
            .clone()
            .expect("BUG: a provider reaches the Activity through a host, which binds it first")
    }

    /// Request `index` is over; what it was.
    #[track_caller]
    fn end(&self, index: usize) -> (RequestKey, Stage) {
        let mut taken = self.taken.borrow_mut();
        let taken = &mut taken[index];
        let over = match taken.stage {
            Stage::Cancelled => Stage::Cancelled,
            Stage::Open(_) | Stage::Outlived | Stage::Ended => Stage::Ended,
        };
        (taken.key, std::mem::replace(&mut taken.stage, over))
    }

    /// End what the providers let go: the requests as cancelled, the
    /// `Intent`s as released.
    fn sweep(&self) {
        let mut gone = Vec::new();
        for taken in self.taken.borrow_mut().iter_mut() {
            if matches!(&taken.stage, Stage::Open(open) if open.ticket.is_released())
                && let Stage::Open(open) = std::mem::replace(&mut taken.stage, Stage::Cancelled)
            {
                gone.push(open);
            }
        }
        gone.extend(
            self.waiting
                .borrow_mut()
                .extract_if(.., |open| open.ticket.is_released()),
        );
        self.held
            .borrow_mut()
            .retain(|held| !held.hold.is_released());
        for open in gone {
            settle(open.answer, Err(ResultRefused::Cancelled));
        }
    }

    /// The answer `code` to the request `token` of `capability`, its `Intent`
    /// held until the provider takes it.
    fn result(
        self: &Rc<Self>,
        capability: &CapabilityId,
        token: ResultToken,
        code: ResultCode,
        carries_intent: bool,
    ) -> crate::capability::ActivityResult {
        let data = carries_intent.then(|| {
            let (data, hold) = self.mint().data(token, self.let_go());
            self.held.borrow_mut().push(Held {
                capability: capability.clone(),
                token,
                hold,
            });
            data
        });
        self.mint().result(code, data)
    }

    /// What a provider's drop of a ticket or an `Intent` calls.
    fn let_go(self: &Rc<Self>) -> Rc<dyn Fn()> {
        let script = Rc::downgrade(self);
        Rc::new(move || {
            if let Some(script) = script.upgrade() {
                script.sweep();
            }
        })
    }

    /// Open a request of `capability` under `key`.
    fn open(
        self: &Rc<Self>,
        completions: &CompletionSource,
        capability: &CapabilityId,
        key: RequestKey,
    ) -> Result<(Open, ResultRequest), ResultRefused> {
        let token = self
            .tokens
            .next()
            .map_err(|_| ResultRefused::TokensExhausted)?;
        let (completion, answer) = completions.pending();
        let mint = self.mint();
        let (ticket, hold) = mint.ticket(token, self.let_go());
        let open = Open {
            capability: capability.clone(),
            key,
            token,
            answer,
            ticket: hold,
        };
        Ok((open, mint.request(ticket, completion)))
    }

    fn settle_with(self: &Rc<Self>, open: Open, earlier: &Earlier) {
        let outcome = Ok(self.result(
            &open.capability,
            open.token,
            earlier.code,
            earlier.carries_intent,
        ));
        settle(open.answer, outcome);
    }

    fn answer_earlier(self: &Rc<Self>, answer: Earlier) {
        self.sweep();
        let oldest = {
            let mut waiting = self.waiting.borrow_mut();
            let at = waiting.iter().position(|open| open.key == answer.key);
            at.map(|at| waiting.remove(at))
        };
        match oldest {
            Some(open) => self.settle_with(open, &answer),
            None => self.earlier.borrow_mut().push_back(answer),
        }
    }

    fn finish(&self) {
        self.sweep();
        self.ended.set(true);
        let mut ended = Vec::new();
        for taken in self.taken.borrow_mut().iter_mut() {
            if matches!(taken.stage, Stage::Open(_))
                && let Stage::Open(open) = std::mem::replace(&mut taken.stage, Stage::Outlived)
            {
                ended.push(open);
            }
        }
        ended.append(&mut self.waiting.borrow_mut());
        self.earlier.borrow_mut().clear();
        self.held.borrow_mut().clear();
        for open in ended {
            settle(open.answer, Err(ResultRefused::ActivityEnded));
        }
    }

    /// How many requests `counts` holds for, a request of an earlier Activity
    /// included.
    fn unanswered(&self, counts: impl Fn(&RequestKey) -> bool) -> usize {
        self.taken
            .borrow()
            .iter()
            .filter(|taken| {
                matches!(taken.stage, Stage::Open(_) | Stage::Outlived) && counts(&taken.key)
            })
            .count()
    }
}

impl ActivityBridge for ScriptedActivity {
    /// The Activity a host offers from now on. One that was offered before
    /// ends first, since its owner's providers went with it.
    fn bind(&self, mint: ResultMint) {
        let offered_before = self.0.mint.borrow().is_some();
        if offered_before && !self.0.ended.get() {
            self.0.finish();
        }
        self.0.mint.replace(Some(mint));
        self.0.ended.set(false);
    }

    fn launch_for_result(
        &self,
        completions: &CompletionSource,
        capability: &CapabilityId,
        key: RequestKey,
        intent: &mut dyn FnMut(IntentFrame) -> bool,
    ) -> Result<ResultRequest, ResultRefused> {
        let script = &self.0;
        if script.ended.get() {
            return Err(ResultRefused::ActivityEnded);
        }
        script.sweep();
        if let Some(refused) = script.refuse_next.take() {
            return Err(refused);
        }
        let of_this = |name: &RequestKey| name.capability() == key.capability();
        let (held, mine) = {
            let held = script.held.borrow();
            let mine = held
                .iter()
                .filter(|held| held.capability == *capability)
                .count();
            (held.len(), mine)
        };
        if script.unanswered(|_| true) >= MAX_OPEN_REQUESTS
            || script.unanswered(of_this) >= MAX_OPEN_REQUESTS_PER_CAPABILITY
            || held >= MAX_OPEN_REQUESTS
            || mine >= MAX_OPEN_REQUESTS_PER_CAPABILITY
        {
            return Err(ResultRefused::TooManyOpen);
        }
        if !intent(IntentFrame::new(empty_frame(), NonNull::dangling())) {
            return Err(ResultRefused::IntentNotMade);
        }
        let (open, request) = script.open(completions, capability, key)?;
        script.taken.borrow_mut().push(Taken {
            key,
            stage: Stage::Open(open),
        });
        Ok(request)
    }

    fn reattach(
        &self,
        completions: &CompletionSource,
        capability: &CapabilityId,
        key: RequestKey,
    ) -> Result<ResultRequest, ResultRefused> {
        let script = &self.0;
        script.reattachments.set(script.reattachments.get() + 1);
        if script.ended.get() {
            return Err(ResultRefused::ActivityEnded);
        }
        script.sweep();
        let earlier = {
            let mut earlier = script.earlier.borrow_mut();
            let at = earlier.iter().position(|earlier| earlier.key == key);
            at.and_then(|at| earlier.remove(at))
        };
        if earlier.is_none() {
            let to_come = script
                .taken
                .borrow()
                .iter()
                .filter(|taken| matches!(taken.stage, Stage::Outlived) && taken.key == key)
                .count();
            let waiting = script.waiting.borrow();
            if waiting.iter().filter(|open| open.key == key).count() >= to_come {
                return Err(ResultRefused::NothingPending);
            }
        }
        let (open, request) = script.open(completions, capability, key)?;
        match earlier {
            Some(earlier) => script.settle_with(open, &earlier),
            None => script.waiting.borrow_mut().push(open),
        }
        Ok(request)
    }

    fn take_data(
        &self,
        capability: &CapabilityId,
        data: ResultIntent,
        f: &mut dyn FnMut(JniFrame),
    ) -> Result<(), DataRefused> {
        let script = &self.0;
        if !script.mint().made(&data) {
            return Err(DataRefused::NotHeld);
        }
        {
            let mut held = script.held.borrow_mut();
            let at = held
                .iter()
                .position(|held| held.token == data.token())
                .ok_or(DataRefused::NotHeld)?;
            if held[at].capability != *capability {
                return Err(DataRefused::OtherCapability);
            }
            held.swap_remove(at);
        }
        script.intents_read.set(script.intents_read.get() + 1);
        f(empty_frame());
        Ok(())
    }

    fn lend(&self, _f: &mut dyn FnMut(JniFrame)) -> bool {
        false
    }

    /// Work is refused with the next refusal the test queued, else run at once
    /// with a frame that lends nothing, as if the main thread took it.
    fn post(&self, work: PostedWork) {
        let script = &self.0;
        script.posts.set(script.posts.get() + 1);
        let refusal = script.post_refusals.borrow_mut().pop_front();
        match refusal {
            Some(reason) => work.refuse(reason),
            None if script.ended.get() => work.refuse(MainThreadRefused::ActivityEnded),
            None => work.run(empty_frame()),
        }
    }
}
