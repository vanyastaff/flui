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
/// answers each as the test says, whatever system the test runs on.
///
/// Cloning shares the one double, which the test keeps while a host
/// [offers](Self::offer) it. Requests are named by the order they were taken
/// in, from 0. The rules are the Android host's: a completion settles at an
/// owner turn and once; a request whose ticket is let go ends as
/// [`ResultRefused::Cancelled`]; past [`MAX_OPEN_REQUESTS_PER_CAPABILITY`]
/// activities a capability has started, or [`MAX_OPEN_REQUESTS`] in all, a
/// request is accepted and then ends as [`ResultRefused::TooManyOpen`], and no
/// activity starts, while with as many answered `Intent`s not taken it is refused
/// at once; the answer to a request of an Activity that ended waits
/// for a reattachment under its key.
///
/// There is no Java behind it. The frames it lends point at nothing, so a
/// provider's JNI calls are compiled for Android alone, or stand behind a seam
/// the test fills; [`Activity::with_java`](crate::capability::Activity::with_java)
/// answers `None`.
#[derive(Clone, Default)]
pub struct ScriptedActivity(Rc<Script>);

/// What a started activity answers with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptedAnswer {
    code: ResultCode,
    carries_intent: bool,
}

impl ScriptedAnswer {
    /// The code `code` with an `Intent`, as a picker answers with what was
    /// picked. A [`ResultCode`] alone converts into an answer without one.
    #[must_use]
    pub const fn with_intent(code: ResultCode) -> Self {
        Self {
            code,
            carries_intent: true,
        }
    }
}

impl From<ResultCode> for ScriptedAnswer {
    fn from(code: ResultCode) -> Self {
        Self {
            code,
            carries_intent: false,
        }
    }
}

/// One offer of a [`ScriptedActivity`] to a host: one Activity. It has ended
/// until the host installs it ([`HostBridge::install_activity`]), and again once
/// a later offer is installed, so a provider of an earlier one reaches nothing.
///
/// [`HostBridge::install_activity`]: crate::capability::HostBridge::install_activity
pub struct OfferedActivity {
    script: Rc<Script>,
    ended: Rc<Cell<bool>>,
}

/// The Activity a host offers now.
struct Live {
    mint: ResultMint,
    /// The offer's mark, set as it ends.
    ended: Rc<Cell<bool>>,
}

#[derive(Default)]
struct Script {
    tokens: ResultTokenMint,
    live: RefCell<Option<Live>>,
    launched_requests: RefCell<Vec<LaunchedRequest>>,
    /// Reattachments whose answer is still to come, oldest first.
    waiting: RefCell<Vec<Open>>,
    /// Answers to requests of earlier Activities, oldest first.
    earlier: RefCell<VecDeque<Earlier>>,
    unclaimed_intents: RefCell<Vec<UnclaimedIntent>>,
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
struct LaunchedRequest {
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
    outcome: Result<ScriptedAnswer, ResultRefused>,
}

/// An answer's `Intent` nobody took yet.
struct UnclaimedIntent {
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

    /// The Activity a host offers its providers from the moment it installs
    /// it ([`HostBridge::install_activity`]); the one offered before ends then.
    ///
    /// [`HostBridge::install_activity`]: crate::capability::HostBridge::install_activity
    #[must_use]
    pub fn offer(&self) -> Rc<OfferedActivity> {
        Rc::new(OfferedActivity {
            script: Rc::clone(&self.0),
            ended: Rc::new(Cell::new(true)),
        })
    }

    /// The answer to a request an earlier Activity took under `key`: it
    /// reaches the oldest reattachment waiting under `key`, or waits for the
    /// next. [`MAX_OPEN_REQUESTS`] wait at most; a later one is let go.
    pub fn earlier_answer(&self, key: RequestKey, answer: impl Into<ScriptedAnswer>) {
        self.0.answer_earlier(Earlier {
            key,
            outcome: Ok(answer.into()),
        });
    }

    /// How many requests were taken.
    #[must_use]
    pub fn taken(&self) -> usize {
        self.0.launched_requests.borrow().len()
    }

    /// The key request `index` was taken under.
    ///
    /// # Panics
    ///
    /// When fewer requests were taken.
    #[must_use]
    pub fn key(&self, index: usize) -> RequestKey {
        self.0.launched_requests.borrow()[index].key
    }

    /// Whether the provider let request `index`'s ticket go before its answer.
    ///
    /// # Panics
    ///
    /// When fewer requests were taken.
    #[must_use]
    pub fn is_cancelled(&self, index: usize) -> bool {
        self.0.sweep();
        matches!(
            self.0.launched_requests.borrow()[index].stage,
            Stage::Cancelled
        )
    }

    /// The activity request `index` started finishes with `answer`. If the
    /// Activity that took the request has ended since, this is an
    /// [`earlier_answer`](Self::earlier_answer).
    ///
    /// # Panics
    ///
    /// When request `index` was never taken, is cancelled, or ended before.
    #[track_caller]
    pub fn answer(&self, index: usize, answer: impl Into<ScriptedAnswer>) {
        self.0.end(index, Ok(answer.into()));
    }

    /// Request `index` ends without an answer, as `refused` says. If the
    /// Activity that took the request has ended since, a reattachment under
    /// its key ends so.
    ///
    /// # Panics
    ///
    /// When request `index` was never taken, is cancelled, or ended before.
    #[track_caller]
    pub fn end(&self, index: usize, refused: ResultRefused) {
        self.0.end(index, Err(refused));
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
        self.0.unclaimed_intents.borrow().len()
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
            .field("offered", &self.0.live.borrow().is_some())
            .finish_non_exhaustive()
    }
}

impl Script {
    fn mint(&self) -> ResultMint {
        self.live
            .borrow()
            .as_ref()
            .map(|live| live.mint.clone())
            .expect("BUG: a request is open only while an Activity is offered")
    }

    /// Request `index` ends with `outcome`.
    #[track_caller]
    fn end(self: &Rc<Self>, index: usize, outcome: Result<ScriptedAnswer, ResultRefused>) {
        self.sweep();
        let (key, stage) = {
            let mut launched_requests = self.launched_requests.borrow_mut();
            let launched_request = &mut launched_requests[index];
            let over = match launched_request.stage {
                Stage::Cancelled => Stage::Cancelled,
                Stage::Open(_) | Stage::Outlived | Stage::Ended => Stage::Ended,
            };
            (
                launched_request.key,
                std::mem::replace(&mut launched_request.stage, over),
            )
        };
        match stage {
            Stage::Open(open) => self.settle_with(open, outcome),
            Stage::Outlived => self.answer_earlier(Earlier { key, outcome }),
            Stage::Ended | Stage::Cancelled => {
                panic!("request {index} under {key:?} is over: it cannot end again")
            }
        }
    }

    /// End what the providers let go: the requests as cancelled, the
    /// `Intent`s as released.
    fn sweep(&self) {
        let mut gone = Vec::new();
        for launched_request in self.launched_requests.borrow_mut().iter_mut() {
            if matches!(&launched_request.stage, Stage::Open(open) if open.ticket.is_released())
                && let Stage::Open(open) =
                    std::mem::replace(&mut launched_request.stage, Stage::Cancelled)
            {
                gone.push(open);
            }
        }
        gone.extend(
            self.waiting
                .borrow_mut()
                .extract_if(.., |open| open.ticket.is_released()),
        );
        self.unclaimed_intents
            .borrow_mut()
            .retain(|unclaimed_intent| !unclaimed_intent.hold.is_released());
        for open in gone {
            settle(open.answer, Err(ResultRefused::Cancelled));
        }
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

    /// Settle `open` with `outcome`, an `Intent` it carries held until the
    /// provider takes it.
    fn settle_with(self: &Rc<Self>, open: Open, outcome: Result<ScriptedAnswer, ResultRefused>) {
        let outcome = outcome.map(|answer| {
            let data = answer.carries_intent.then(|| {
                let (data, hold) = self.mint().data(open.token, self.let_go());
                self.unclaimed_intents.borrow_mut().push(UnclaimedIntent {
                    capability: open.capability.clone(),
                    token: open.token,
                    hold,
                });
                data
            });
            self.mint().result(answer.code, data)
        });
        settle(open.answer, outcome);
    }

    fn answer_earlier(self: &Rc<Self>, answer: Earlier) {
        self.sweep();
        let oldest = {
            let mut waiting = self.waiting.borrow_mut();
            let at = waiting.iter().position(|open| open.key == answer.key);
            at.map(|at| waiting.remove(at))
        };
        if let Some(open) = oldest {
            self.settle_with(open, answer.outcome);
            return;
        }
        let mut earlier = self.earlier.borrow_mut();
        if earlier.len() < MAX_OPEN_REQUESTS {
            earlier.push_back(answer);
        }
    }

    /// End the Activity offered now, if one is.
    fn finish(&self) {
        let Some(live) = self.live.take() else {
            return;
        };
        live.ended.set(true);
        self.sweep();
        let mut ended = Vec::new();
        for launched_request in self.launched_requests.borrow_mut().iter_mut() {
            if matches!(launched_request.stage, Stage::Open(_))
                && let Stage::Open(open) =
                    std::mem::replace(&mut launched_request.stage, Stage::Outlived)
            {
                ended.push(open);
            }
        }
        ended.append(&mut self.waiting.borrow_mut());
        self.earlier.borrow_mut().clear();
        self.unclaimed_intents.borrow_mut().clear();
        for open in ended {
            settle(open.answer, Err(ResultRefused::ActivityEnded));
        }
    }

    /// How many requests `counts` holds for, a request of an earlier Activity
    /// included.
    fn unanswered(&self, counts: impl Fn(&RequestKey) -> bool) -> usize {
        self.launched_requests
            .borrow()
            .iter()
            .filter(|launched_request| {
                matches!(launched_request.stage, Stage::Open(_) | Stage::Outlived)
                    && counts(&launched_request.key)
            })
            .count()
    }
}

impl OfferedActivity {
    /// The Activity ends, unless it has already: what [`ScriptedActivity::finish`]
    /// does, while no later offer took its place. A host calls it before its
    /// providers go, as Android's does, so an answer still to come waits for
    /// the next Activity.
    pub fn end(&self) {
        if !self.ended.get() {
            self.script.finish();
        }
    }

    /// Whether `capability` may launch now. An activity that is started holds
    /// its place in Android, which answers one past the bound later.
    fn admits(&self, capability: &CapabilityId) -> Result<(), ResultRefused> {
        if self.ended.get() {
            return Err(ResultRefused::ActivityEnded);
        }
        self.script.sweep();
        let unclaimed_intents = self.script.unclaimed_intents.borrow();
        let mine = unclaimed_intents
            .iter()
            .filter(|unclaimed_intent| unclaimed_intent.capability == *capability)
            .count();
        if unclaimed_intents.len() >= MAX_OPEN_REQUESTS || mine >= MAX_OPEN_REQUESTS_PER_CAPABILITY
        {
            return Err(ResultRefused::TooManyOpen);
        }
        Ok(())
    }
}

impl fmt::Debug for OfferedActivity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OfferedActivity")
            .field("ended", &self.ended.get())
            .finish_non_exhaustive()
    }
}

impl ActivityBridge for OfferedActivity {
    /// The Activity a host offers from now on; the one offered before ends.
    fn bind(&self, mint: ResultMint) {
        self.script.finish();
        self.ended.set(false);
        self.script.live.replace(Some(Live {
            mint,
            ended: Rc::clone(&self.ended),
        }));
    }

    fn launch_for_result(
        &self,
        completions: &CompletionSource,
        capability: &CapabilityId,
        key: RequestKey,
        intent: &mut dyn FnMut(IntentFrame) -> bool,
    ) -> Result<ResultRequest, ResultRefused> {
        let script = &self.script;
        self.admits(capability)?;
        if let Some(refused) = script.refuse_next.take() {
            return Err(refused);
        }
        if !intent(IntentFrame::new(empty_frame(), NonNull::dangling())) {
            return Err(ResultRefused::IntentNotMade);
        }
        // The closure is the provider's: it may have launched, or ended this.
        self.admits(capability)?;
        let of_this = |name: &RequestKey| name.capability() == key.capability();
        let too_many = script.unanswered(|_| true) >= MAX_OPEN_REQUESTS
            || script.unanswered(of_this) >= MAX_OPEN_REQUESTS_PER_CAPABILITY;
        let (open, request) = script.open(completions, capability, key)?;
        if too_many {
            settle(open.answer, Err(ResultRefused::TooManyOpen));
        } else {
            script.launched_requests.borrow_mut().push(LaunchedRequest {
                key,
                stage: Stage::Open(open),
            });
        }
        Ok(request)
    }

    fn reattach(
        &self,
        completions: &CompletionSource,
        capability: &CapabilityId,
        key: RequestKey,
    ) -> Result<ResultRequest, ResultRefused> {
        let script = &self.script;
        script.reattachments.set(script.reattachments.get() + 1);
        if self.ended.get() {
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
                .launched_requests
                .borrow()
                .iter()
                .filter(|launched_request| {
                    matches!(launched_request.stage, Stage::Outlived) && launched_request.key == key
                })
                .count();
            let waiting = script.waiting.borrow();
            if waiting.iter().filter(|open| open.key == key).count() >= to_come {
                return Err(ResultRefused::NothingPending);
            }
        }
        let (open, request) = script.open(completions, capability, key)?;
        match earlier {
            Some(earlier) => script.settle_with(open, earlier.outcome),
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
        let script = &self.script;
        if self.ended.get() || !script.mint().made(&data) {
            return Err(DataRefused::NotHeld);
        }
        {
            let mut unclaimed_intents = script.unclaimed_intents.borrow_mut();
            let at = unclaimed_intents
                .iter()
                .position(|unclaimed_intent| unclaimed_intent.token == data.token())
                .ok_or(DataRefused::NotHeld)?;
            if unclaimed_intents[at].capability != *capability {
                return Err(DataRefused::OtherCapability);
            }
            unclaimed_intents.swap_remove(at);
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
        let script = &self.script;
        script.posts.set(script.posts.get() + 1);
        if self.ended.get() {
            work.refuse(MainThreadRefused::ActivityEnded);
            return;
        }
        let refusal = script.post_refusals.borrow_mut().pop_front();
        match refusal {
            Some(reason) => work.refuse(reason),
            None => work.run(empty_frame()),
        }
    }
}
