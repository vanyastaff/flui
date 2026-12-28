//! Regression tests for `TextInputOwner` lifecycle/host invariants and
//! `HapticsHost::next_wake` borrow-scope safety.

use std::{
    cell::{Cell, RefCell},
    fmt::Write as _,
    num::NonZeroU32,
    panic::{AssertUnwindSafe, catch_unwind},
    rc::Rc,
    time::Duration,
};

use flui_foundation::{
    ManualClock, MonotonicClock,
    geometry::{Bounds, Point},
    panic::payload_text,
};
use flui_interaction::{
    __runtime::{CloseMode, close_text_input, withdraw_text_input},
    binding::GestureBinding,
    haptics::HapticsHost,
    testing::InMemoryTextStore,
    text_input::{TextInputBackend, TextInputClient, TextInputHandle, TextInputOwner},
};
use flui_platform::{
    HapticFeedback, ImeEvent, PlatformTextInput,
    haptics::{HapticOutcome, HapticRequest, HapticTiming, PlatformHaptics},
    testing::FakeHaptics,
    text::store::{
        CommitGate, CompositionEnd, LockGrant, LockOutcome, LockTiming, PressTarget, TextStore,
        TextStoreError, TextStoreHost, TextStoreHostError, TextStoreObserver, TextStoreStatus,
        commit_composition_in_place, project_ime_event,
    },
};

type EnableHook = Rc<dyn Fn(u32)>;

/// A `TextStore` wrapper that counts `pending_grants`, `run_deferred_grants`,
/// `request_lock` (`read_now`), and `Drop` invocations, with optional hooks.
struct InstrumentedStore {
    inner: Rc<InMemoryTextStore>,
    pending_calls: Rc<Cell<u32>>,
    run_calls: Rc<Cell<u32>>,
    lock_calls: Rc<Cell<u32>>,
    drops: Rc<Cell<u32>>,
    on_run: RefCell<Option<Box<dyn FnOnce()>>>,
    on_pending: RefCell<Option<Box<dyn FnOnce()>>>,
    on_lock: RefCell<Option<Box<dyn FnOnce()>>>,
    on_drop: RefCell<Option<Box<dyn FnOnce()>>>,
    serving_handle: RefCell<Option<TextInputHandle>>,
    gate: RefCell<Option<CommitGate>>,
}

impl InstrumentedStore {
    fn new(text: &str) -> Rc<Self> {
        Rc::new(Self {
            inner: InMemoryTextStore::new(text),
            pending_calls: Rc::new(Cell::new(0)),
            run_calls: Rc::new(Cell::new(0)),
            lock_calls: Rc::new(Cell::new(0)),
            drops: Rc::new(Cell::new(0)),
            on_run: RefCell::new(None),
            on_pending: RefCell::new(None),
            on_lock: RefCell::new(None),
            on_drop: RefCell::new(None),
            serving_handle: RefCell::new(None),
            gate: RefCell::new(None),
        })
    }
}

impl Drop for InstrumentedStore {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        if let Some(cb) = self.on_drop.borrow_mut().take() {
            cb();
        }
    }
}

impl TextStore for InstrumentedStore {
    fn status(&self) -> TextStoreStatus {
        self.inner.status()
    }

    fn request_lock(
        &self,
        grant: LockGrant,
        timing: LockTiming,
    ) -> Result<LockOutcome, TextStoreError> {
        self.lock_calls.set(self.lock_calls.get() + 1);
        if let Some(cb) = self.on_lock.borrow_mut().take() {
            cb();
        }
        self.inner.request_lock(grant, timing)
    }

    fn run_deferred_grants(&self) -> usize {
        self.run_calls.set(self.run_calls.get() + 1);
        if let Some(cb) = self.on_run.borrow_mut().take() {
            cb();
        }
        if let Some(handle) = self.serving_handle.borrow().as_ref()
            && handle.ensure_serving().is_err()
        {
            return 0;
        }
        self.inner.run_deferred_grants()
    }

    fn pending_grants(&self) -> usize {
        self.pending_calls.set(self.pending_calls.get() + 1);
        if let Some(cb) = self.on_pending.borrow_mut().take() {
            cb();
        }
        self.inner.pending_grants()
    }

    fn set_commit_gate(&self, gate: CommitGate) {
        *self.gate.borrow_mut() = Some(gate.clone());
        self.inner.set_commit_gate(gate);
    }

    fn set_observer(&self, observer: Option<Rc<dyn TextStoreObserver>>) {
        self.inner.set_observer(observer);
    }

    fn press_target_at(&self, point: Point<f64>) -> Result<PressTarget, TextStoreError> {
        self.inner.press_target_at(point)
    }
}

struct PushPlatform {
    allowed: Cell<bool>,
    enable_calls: Cell<u32>,
    disable_calls: Cell<u32>,
    on_enable: RefCell<Option<EnableHook>>,
    on_disable: RefCell<Option<EnableHook>>,
}

impl PushPlatform {
    fn new() -> Rc<Self> {
        Rc::new(Self {
            allowed: Cell::new(false),
            enable_calls: Cell::new(0),
            disable_calls: Cell::new(0),
            on_enable: RefCell::new(None),
            on_disable: RefCell::new(None),
        })
    }
}

impl PlatformTextInput for PushPlatform {
    fn set_ime_allowed(&self, allowed: bool) {
        if allowed {
            let count = self.enable_calls.get() + 1;
            self.enable_calls.set(count);
            self.allowed.set(true);
            let hook = self.on_enable.borrow().clone();
            if let Some(cb) = hook {
                cb(count);
            }
        } else {
            let count = self.disable_calls.get() + 1;
            self.disable_calls.set(count);
            let hook = self.on_disable.borrow().clone();
            if let Some(cb) = hook {
                cb(count);
            }
            self.allowed.set(false);
        }
    }

    fn set_ime_cursor_area(&self, _area: Bounds<f64>) {}
    fn set_field_status(&self, _status: TextStoreStatus) {}
    fn discard_composition(&self) {}
}

#[test]
fn run_deferred_grants_honors_withdrawn_lifecycle() {
    // Subcase A: Calling `run_deferred_grants()` or `dispatch()` while `Withdrawn` must
    // leave parked failures, retired stores, queued host ops, and `put_off` entries
    // untouched until `close_with_mode(PreservingFailure)`.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let store = InstrumentedStore::new("abc");
        let pending_calls = Rc::clone(&store.pending_calls);
        let run_calls = Rc::clone(&store.run_calls);
        let drops = Rc::clone(&store.drops);
        owner.set_transaction_open(true);
        let tok = handle
            .attach(TextInputClient::new(store.clone()))
            .expect("attach");
        let gate = store
            .gate
            .borrow()
            .clone()
            .expect("attach installed commit gate");
        let _ = handle.detach(tok).expect("detach");
        drop(store);
        owner.set_transaction_open(false);

        gate.defer_failure(Box::new("parked-before-withdraw"));
        withdraw_text_input(&owner);
        pending_calls.set(0);
        run_calls.set(0);

        owner.dispatch(&ImeEvent::Commit("x".to_owned()));
        assert!(
            owner.holds_failure(),
            "withdrawn owner must not consume parked failure in dispatch"
        );

        let ran = owner.run_deferred_grants();
        assert_eq!(ran, 0);
        assert!(
            owner.holds_failure(),
            "withdrawn owner must not consume parked failure ahead of close_with_mode"
        );
        assert_eq!(
            pending_calls.get(),
            0,
            "withdrawn owner must not call store.pending_grants() in run_deferred_grants"
        );
        assert_eq!(
            run_calls.get(),
            0,
            "withdrawn owner must not run deferred grants"
        );
        assert_eq!(
            drops.get(),
            0,
            "withdrawn owner must leave retired stores alive until close_with_mode"
        );

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(
            drops.get(),
            1,
            "close_with_mode must retire the deferred stores"
        );
    }

    // Subcase B: With `[s0, s1, s2]` in `state.retired`, `s0` finishes at index 0 and
    // `s1` withdraws at index 1 while `s2` waits behind it. Neither `s0` (already run)
    // nor `s1`/`s2` may have `pending_grants()` invoked or be dropped before
    // `close_with_mode`.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let s0 = InstrumentedStore::new("zero");
        let s0_pending = Rc::clone(&s0.pending_calls);
        let s0_drops = Rc::clone(&s0.drops);
        let s1 = InstrumentedStore::new("one");
        let s1_pending = Rc::clone(&s1.pending_calls);
        let s1_drops = Rc::clone(&s1.drops);
        let s2 = InstrumentedStore::new("two");
        let s2_pending = Rc::clone(&s2.pending_calls);
        let s2_runs = Rc::clone(&s2.run_calls);
        let s2_drops = Rc::clone(&s2.drops);

        owner.set_transaction_open(true);
        let _t0 = handle
            .attach(TextInputClient::new(s0.clone()))
            .expect("attach s0");
        let _t1 = handle
            .attach(TextInputClient::new(s1.clone()))
            .expect("attach s1");
        let t2 = handle
            .attach(TextInputClient::new(s2.clone()))
            .expect("attach s2");
        let _ = handle.detach(t2).expect("detach s2");

        let owner_cb = Rc::clone(&owner);
        *s1.on_run.borrow_mut() = Some(Box::new(move || {
            withdraw_text_input(&owner_cb);
        }));

        drop(s0);
        drop(s1);
        drop(s2);
        owner.set_transaction_open(false);

        s0_pending.set(0);
        s1_pending.set(0);
        s2_pending.set(0);
        s2_runs.set(0);

        let _ = owner.run_deferred_grants();
        assert_eq!(
            s2_runs.get(),
            0,
            "grant behind mid-loop withdraw must not run"
        );
        assert_eq!(
            s0_pending.get(),
            0,
            "mid-loop withdraw must not invoke pending_grants on already-run S0"
        );
        assert_eq!(
            s1_pending.get(),
            0,
            "mid-loop withdraw must not invoke pending_grants on S1"
        );
        assert_eq!(
            s2_pending.get(),
            0,
            "mid-loop withdraw must not invoke pending_grants on S2"
        );
        assert_eq!(
            s0_drops.get(),
            0,
            "mid-loop withdraw must not drop already-run S0 before close_with_mode"
        );
        assert_eq!(
            s1_drops.get(),
            0,
            "mid-loop withdraw must not drop retired S1 before close_with_mode"
        );
        assert_eq!(
            s2_drops.get(),
            0,
            "mid-loop withdraw must not drop retired S2 before close_with_mode"
        );

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(s0_drops.get(), 1);
        assert_eq!(s1_drops.get(), 1);
        assert_eq!(s2_drops.get(), 1);
    }

    // Subcase C: A grant that withdraws the owner and then panics must not cause
    // `run_through_failures` to re-invoke `run_deferred_grants` on remaining grants
    // queued in the same store.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let store = InstrumentedStore::new("two-grants");
        let drops = Rc::clone(&store.drops);
        let second_grant_ran = Rc::new(Cell::new(false));
        owner.set_transaction_open(true);
        let tok = handle
            .attach(TextInputClient::new(store.clone()))
            .expect("attach");
        let owner_cb = Rc::clone(&owner);
        assert_eq!(
            store.request_lock(
                LockGrant::read(move |_| {
                    withdraw_text_input(&owner_cb);
                    panic!("withdraw-and-panic");
                }),
                LockTiming::Async,
            ),
            Ok(LockOutcome::Deferred)
        );
        let second_flag = Rc::clone(&second_grant_ran);
        assert_eq!(
            store.request_lock(
                LockGrant::read(move |_| {
                    second_flag.set(true);
                }),
                LockTiming::Async,
            ),
            Ok(LockOutcome::Deferred)
        );
        let _ = handle.detach(tok).expect("detach");
        drop(store);
        owner.set_transaction_open(false);

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = owner.run_deferred_grants();
        }));
        let err = failed.expect_err("panic from withdrawing grant must resume");
        assert_eq!(payload_text(err.as_ref()), Some("withdraw-and-panic"));
        assert!(
            !second_grant_ran.get(),
            "second grant on the same store must not run after grant 1 withdrew and panicked"
        );
        assert_eq!(
            drops.get(),
            0,
            "store must remain alive until close_with_mode after withdraw-and-panic"
        );

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(drops.get(), 1);
    }

    // Subcase D: If `s1.pending_grants()` withdraws the owner after the run loop,
    // `s2.pending_grants()` must not be called and neither store may drop early.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let s1 = InstrumentedStore::new("p1");
        let s1_drops = Rc::clone(&s1.drops);
        let s2 = InstrumentedStore::new("p2");
        let s2_pending = Rc::clone(&s2.pending_calls);
        let s2_drops = Rc::clone(&s2.drops);

        owner.set_transaction_open(true);
        let _t1 = handle
            .attach(TextInputClient::new(s1.clone()))
            .expect("attach s1");
        let t2 = handle
            .attach(TextInputClient::new(s2.clone()))
            .expect("attach s2");
        let _ = handle.detach(t2).expect("detach s2");

        let owner_cb = Rc::clone(&owner);
        *s1.on_pending.borrow_mut() = Some(Box::new(move || {
            withdraw_text_input(&owner_cb);
        }));
        drop(s1);
        drop(s2);
        owner.set_transaction_open(false);
        s2_pending.set(0);

        let _ = owner.run_deferred_grants();
        assert_eq!(
            s2_pending.get(),
            0,
            "s2.pending_grants must not run after s1.pending_grants withdrew"
        );
        assert_eq!(s1_drops.get(), 0, "s1 must not drop early after withdraw");
        assert_eq!(s2_drops.get(), 0, "s2 must not drop early after withdraw");

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(s1_drops.get(), 1);
        assert_eq!(s2_drops.get(), 1);
    }

    // Subcase E: Pull host with `CompositionEnd::Deferred` (`state.put_off`) and queued
    // `host_ops` honors `Withdrawn` at entry, after `run_store_grants`, and mid-loop in
    // `forget_what_ended` (including retaining a detached store without dropping early).
    {
        struct DeferredPullHost {
            focus_calls: Cell<u32>,
            complete_calls: Cell<u32>,
        }

        impl TextStoreHost for DeferredPullHost {
            fn focus_store(&self, _store: Option<Rc<dyn TextStore>>) {
                self.focus_calls.set(self.focus_calls.get() + 1);
            }

            fn complete_composition(
                &self,
                _store: &Rc<dyn TextStore>,
            ) -> Result<CompositionEnd, TextStoreHostError> {
                self.complete_calls.set(self.complete_calls.get() + 1);
                Ok(CompositionEnd::Deferred)
            }

            fn show_keyboard(&self, _store: &Rc<dyn TextStore>) {}
        }

        // E1: Already withdrawn with queued `host_ops` and a `put_off` store.
        {
            let host = Rc::new(DeferredPullHost {
                focus_calls: Cell::new(0),
                complete_calls: Cell::new(0),
            });
            let owner = TextInputOwner::new(TextInputBackend::Pull(host.clone()));
            let handle = owner.handle();

            let p1 = InstrumentedStore::new("p1");
            let tok = handle
                .attach(TextInputClient::new(p1.clone()))
                .expect("attach p1");
            owner.complete_composition();
            assert_eq!(host.complete_calls.get(), 1);

            owner.set_transaction_open(true);
            let _ = handle.detach(tok).expect("queue focus(None) op");
            owner.set_transaction_open(false);

            let focus_before = host.focus_calls.get();
            p1.lock_calls.set(0);
            withdraw_text_input(&owner);

            assert_eq!(owner.run_deferred_grants(), 0);
            assert_eq!(
                host.focus_calls.get(),
                focus_before,
                "withdrawn owner must not drain queued pull host_ops"
            );
            assert_eq!(
                p1.lock_calls.get(),
                0,
                "withdrawn owner must not query put_off store via read_now"
            );
            close_text_input(&owner, CloseMode::PreservingFailure);
        }

        // E2: Mid-`run_store_grants` withdraw skips `forget_what_ended` on `p1`.
        {
            let host = Rc::new(DeferredPullHost {
                focus_calls: Cell::new(0),
                complete_calls: Cell::new(0),
            });
            let owner = TextInputOwner::new(TextInputBackend::Pull(host));
            let handle = owner.handle();

            let p1 = InstrumentedStore::new("p1");
            let p1_locks = Rc::clone(&p1.lock_calls);
            let _tok = handle
                .attach(TextInputClient::new(p1.clone()))
                .expect("attach p1");
            owner.complete_composition();

            let owner_cb = Rc::clone(&owner);
            *p1.on_run.borrow_mut() = Some(Box::new(move || {
                withdraw_text_input(&owner_cb);
            }));
            p1_locks.set(0);

            let _ = owner.run_deferred_grants();
            assert_eq!(
                p1_locks.get(),
                0,
                "forget_what_ended must not run after run_store_grants withdrew the owner"
            );
            close_text_input(&owner, CloseMode::PreservingFailure);
        }

        // E3: Mid-`forget_what_ended` withdraw (with detach of `p1`) skips `p2` and
        // retains `p1` until `close_with_mode`.
        {
            let host = Rc::new(DeferredPullHost {
                focus_calls: Cell::new(0),
                complete_calls: Cell::new(0),
            });
            let owner = TextInputOwner::new(TextInputBackend::Pull(host));
            let handle = owner.handle();

            let p1 = InstrumentedStore::new("p1");
            let p1_drops = Rc::clone(&p1.drops);
            let p2 = InstrumentedStore::new("p2");

            // Put both `p1` and `p2` into `state.put_off` via `CompositionEnd::Deferred`.
            // Keep `p2` alive in this scope so `owed.store.upgrade()` succeeds in
            // `forget_what_ended`; re-attach `p1` as active so `owner` is its sole
            // strong owner once we drop our local `p1`.
            let _t1 = handle
                .attach(TextInputClient::new(p1.clone()))
                .expect("attach p1");
            owner.complete_composition();
            let _t2 = handle
                .attach(TextInputClient::new(p2.clone()))
                .expect("attach p2");
            owner.complete_composition();
            let t1_again = handle
                .attach(TextInputClient::new(p1.clone()))
                .expect("reattach p1");

            let owner_cb = Rc::clone(&owner);
            *p1.on_lock.borrow_mut() = Some(Box::new(move || {
                // Detach `p1` outside a transaction so the local `store` in
                // `forget_what_ended` becomes the sole strong `Rc`, then withdraw.
                let _ = handle.detach(t1_again).expect("detach p1");
                withdraw_text_input(&owner_cb);
            }));
            drop(p1);
            p2.lock_calls.set(0);

            let _ = owner.run_deferred_grants();
            assert_eq!(
                p2.lock_calls.get(),
                0,
                "forget_what_ended must stop before querying p2 once p1 withdrew"
            );
            assert_eq!(
                p1_drops.get(),
                0,
                "forget_what_ended must keep detached p1 alive until close_with_mode after withdraw"
            );

            close_text_input(&owner, CloseMode::PreservingFailure);
            assert_eq!(p1_drops.get(), 1);
            drop(p2);
        }
    }

    // Subcase F: If `s0`'s `Drop` withdraws the owner during `run_store_grants`
    // retirement, `s1` behind it must stay alive until `close_with_mode`.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let s0 = InstrumentedStore::new("d0");
        let s0_drops = Rc::clone(&s0.drops);
        let s1 = InstrumentedStore::new("d1");
        let s1_drops = Rc::clone(&s1.drops);

        owner.set_transaction_open(true);
        let _t0 = handle
            .attach(TextInputClient::new(s0.clone()))
            .expect("attach s0");
        let t1 = handle
            .attach(TextInputClient::new(s1.clone()))
            .expect("attach s1");
        let _ = handle.detach(t1).expect("detach s1");

        let owner_cb = Rc::clone(&owner);
        *s0.on_drop.borrow_mut() = Some(Box::new(move || {
            withdraw_text_input(&owner_cb);
        }));
        drop(s0);
        drop(s1);
        owner.set_transaction_open(false);

        let _ = owner.run_deferred_grants();
        assert_eq!(s0_drops.get(), 1, "s0 dropped and withdrew the owner");
        assert_eq!(
            s1_drops.get(),
            0,
            "s1 must stay alive until close_with_mode after s0::drop withdrew"
        );

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(s1_drops.get(), 1);
    }

    // Subcase G: Mid-`dispatch` detach + withdraw retains both the detached store
    // and its `on_session_start` callback until `close_with_mode`.
    {
        struct CallbackDrop(Rc<Cell<u32>>);
        impl Drop for CallbackDrop {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }

        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let handle = owner.handle();

        let store = InstrumentedStore::new("disp");
        let store_drops = Rc::clone(&store.drops);
        let cb_drops = Rc::new(Cell::new(0));
        let cb_guard = CallbackDrop(Rc::clone(&cb_drops));
        let tok_slot = Rc::new(Cell::new(None));
        let tok_slot_cb = Rc::clone(&tok_slot);
        let handle_cb = handle.clone();
        let owner_cb = Rc::clone(&owner);

        let client = TextInputClient::new(store).on_session_start(move || {
            let _keep = &cb_guard;
            let tok = tok_slot_cb.get().expect("token recorded");
            let _ = handle_cb.detach(tok).expect("detach inside dispatch");
            withdraw_text_input(&owner_cb);
        });
        let tok = handle.attach(client).expect("attach");
        tok_slot.set(Some(tok));

        owner.dispatch(&ImeEvent::Enabled);
        assert_eq!(
            store_drops.get(),
            0,
            "dispatch must retain detached store until close_with_mode after withdraw"
        );
        assert_eq!(
            cb_drops.get(),
            0,
            "dispatch must retain detached session callback until close_with_mode after withdraw"
        );

        close_text_input(&owner, CloseMode::PreservingFailure);
        assert_eq!(store_drops.get(), 1);
        assert_eq!(cb_drops.get(), 1);
    }
}

#[test]
fn host_op_left_owe_what_waits_enters_serving_when_closed_during_pending_grants() {
    struct DeferCommitHost {
        focused: RefCell<Option<Rc<dyn TextStore>>>,
        owner: RefCell<Option<Rc<TextInputOwner>>>,
    }

    impl TextStoreHost for DeferCommitHost {
        fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
            let left = std::mem::replace(&mut *self.focused.borrow_mut(), store);
            if let Some(left) = left {
                // Queue a deferred commit grant while the presentation's gate is
                // shut so `left.pending_grants() > 0` when `HostOp::Left` runs
                // immediately after `HostOp::Focus(None)`.
                let owner = self.owner.borrow().clone().expect("owner registered");
                owner.set_transaction_open(true);
                let outcome = commit_composition_in_place(&*left, drop);
                assert_eq!(outcome, Ok(LockOutcome::Deferred));
                owner.set_transaction_open(false);
            }
        }

        fn complete_composition(
            &self,
            _store: &Rc<dyn TextStore>,
        ) -> Result<CompositionEnd, TextStoreHostError> {
            Ok(CompositionEnd::Committed)
        }

        fn show_keyboard(&self, _store: &Rc<dyn TextStore>) {}
    }

    let host = Rc::new(DeferCommitHost {
        focused: RefCell::new(None),
        owner: RefCell::new(None),
    });
    let owner = TextInputOwner::new(TextInputBackend::Pull(host.clone()));
    *host.owner.borrow_mut() = Some(Rc::clone(&owner));
    let handle = owner.handle();

    let store = InstrumentedStore::new("ab");
    *store.serving_handle.borrow_mut() = Some(handle.clone());
    let tok = handle
        .attach(TextInputClient::new(store.clone()))
        .expect("attach");

    // Put the store into an active composition.
    let applied = project_ime_event(
        &*store.inner,
        &ImeEvent::Preedit {
            text: "かな".to_owned(),
            cursor: Some((0, 0)),
        },
        drop,
    );
    assert_eq!(applied, Ok(LockOutcome::Granted));
    assert!(store.inner.composition().is_some());

    // Closing the owner inside `pending_grants()` during `HostOp::Left` triggers
    // `owe_what_waits`'s `OwnerLifecycle::Closed` branch. `owe_what_waits` must enter
    // `self.serving` so `handle.ensure_serving()` succeeds and commits the composition.
    let owner_cb = Rc::clone(&owner);
    *store.on_pending.borrow_mut() = Some(Box::new(move || {
        owner_cb.close();
    }));

    let _ = handle.detach(tok).expect("detach");
    *host.owner.borrow_mut() = None;
    assert_eq!(
        store.inner.composition(),
        None,
        "HostOp::Left -> owe_what_waits must enter self.serving so queued composition commit runs"
    );
}

#[test]
fn pull_host_focus_store_none_panic_retries_on_close_and_drop() {
    struct StickyUnfocusPanicHost {
        focused: RefCell<Option<Rc<dyn TextStore>>>,
        unfocus_calls: Cell<u32>,
        panic_first_unfocus: Cell<bool>,
    }

    impl TextStoreHost for StickyUnfocusPanicHost {
        fn focus_store(&self, store: Option<Rc<dyn TextStore>>) {
            if store.is_none() {
                self.unfocus_calls.set(self.unfocus_calls.get() + 1);
                // Panics before clearing `self.focused`.
                assert!(!self.panic_first_unfocus.replace(false), "focus-none-panic");
            }
            *self.focused.borrow_mut() = store;
        }

        fn complete_composition(
            &self,
            store: &Rc<dyn TextStore>,
        ) -> Result<CompositionEnd, TextStoreHostError> {
            let _ = commit_composition_in_place(&**store, |_| {});
            Ok(CompositionEnd::Committed)
        }

        fn show_keyboard(&self, _store: &Rc<dyn TextStore>) {}
    }

    for explicit_close in [true, false] {
        let host = Rc::new(StickyUnfocusPanicHost {
            focused: RefCell::new(None),
            unfocus_calls: Cell::new(0),
            panic_first_unfocus: Cell::new(true),
        });
        let owner = TextInputOwner::new(TextInputBackend::Pull(host.clone()));
        let handle = owner.handle();
        let store = InMemoryTextStore::new("hi");
        let tok = handle.attach(TextInputClient::new(store)).expect("attach");
        assert!(host.focused.borrow().is_some());

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = handle.detach(tok);
        }));
        let err = failed.expect_err("first focus_store(None) panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("focus-none-panic"));
        assert_eq!(host.unfocus_calls.get(), 1);
        assert!(
            host.focused.borrow().is_some(),
            "sticky host still holds store after panicking focus_store(None)"
        );

        drop(handle);
        if explicit_close {
            owner.close();
        } else {
            drop(owner);
        }

        assert_eq!(
            host.unfocus_calls.get(),
            2,
            "explicit_close={explicit_close}: close/Drop must retry focus_store(None) after earlier unwind"
        );
        assert!(
            host.focused.borrow().is_none(),
            "explicit_close={explicit_close}: pull host must not leak focus after teardown"
        );
    }
}

#[test]
fn push_platform_stale_enable_does_not_clobber_platform_enabled_after_reentrant_detach_and_failed_reenable()
 {
    // Case 1: Inner reentrant detach + failing re-enable leaves `platform_enabled == false`,
    // and the stale outer enable return must not overwrite it to `true`.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform.clone()));
        let handle = owner.handle();

        let s1 = InMemoryTextStore::new("1");
        let s2 = InMemoryTextStore::new("2");
        let s3 = InMemoryTextStore::new("3");
        let s4 = InMemoryTextStore::new("4");

        let handle_cb = handle.clone();
        let platform_cb = Rc::clone(&platform);
        let s2_cb = Rc::clone(&s2);
        let s3_cb = Rc::clone(&s3);
        *platform.on_enable.borrow_mut() = Some(Rc::new(move |call_num| {
            if call_num == 1 {
                let tok_2 = handle_cb
                    .attach(TextInputClient::new(s2_cb.clone()))
                    .expect("reentrant attach s2");
                let _ = handle_cb.detach(tok_2).expect("reentrant detach s2");
                let _ = handle_cb
                    .attach(TextInputClient::new(s3_cb.clone()))
                    .expect("reentrant attach s3 with parked enable panic");
                assert!(
                    !platform_cb.allowed.get(),
                    "platform IME must be disabled after call 3 panicked"
                );
            } else if call_num == 3 {
                platform_cb.allowed.set(false);
                panic!("reentrant-enable-panic");
            }
        }));

        let _tok_1 = handle
            .attach(TextInputClient::new(s1))
            .expect("outer attach s1");
        assert!(
            !platform.allowed.get(),
            "platform IME is still disabled after call 1 returned"
        );

        let _tok_4 = handle
            .attach(TextInputClient::new(s4))
            .expect("subsequent attach s4");
        assert_eq!(
            platform.enable_calls.get(),
            4,
            "subsequent attach must retry set_ime_allowed(true) after stale outer enable"
        );
        assert!(
            platform.allowed.get(),
            "platform IME must be enabled after subsequent attach retries"
        );
    }

    // Case 2: Inner reentrant enable succeeds (both with and without an intervening detach).
    // The stale outer return must preserve `platform_enabled == true` so the next attach
    // makes no redundant `set_ime_allowed(true)` call.
    for with_detach in [false, true] {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform.clone()));
        let handle = owner.handle();

        let s1 = InMemoryTextStore::new("1");
        let s2 = InMemoryTextStore::new("2");
        let s3 = InMemoryTextStore::new("3");

        let handle_cb = handle.clone();
        let s2_cb = Rc::clone(&s2);
        let tok_slot = Rc::new(RefCell::new(None));
        *platform.on_enable.borrow_mut() = Some(Rc::new(move |call_num| {
            if call_num == 1 {
                if with_detach {
                    let tok_2 = handle_cb
                        .attach(TextInputClient::new(s2_cb.clone()))
                        .expect("reentrant attach s2");
                    let _ = handle_cb.detach(tok_2).expect("reentrant detach s2");
                    let tok_2b = handle_cb
                        .attach(TextInputClient::new(s2_cb.clone()))
                        .expect("reentrant re-attach s2");
                    *tok_slot.borrow_mut() = Some(tok_2b);
                } else {
                    let tok_2 = handle_cb
                        .attach(TextInputClient::new(s2_cb.clone()))
                        .expect("reentrant attach s2 without detach");
                    *tok_slot.borrow_mut() = Some(tok_2);
                }
            }
        }));

        let _tok_1 = handle
            .attach(TextInputClient::new(s1))
            .expect("outer attach s1");
        let expected_before = if with_detach { 3 } else { 2 };
        assert_eq!(platform.enable_calls.get(), expected_before);

        let _tok_3 = handle
            .attach(TextInputClient::new(s3))
            .expect("subsequent attach s3");
        assert_eq!(
            platform.enable_calls.get(),
            expected_before,
            "with_detach={with_detach}: stale outer return must preserve platform_enabled == true"
        );
    }
}

#[test]
fn push_platform_detach_disable_panic_retries_on_close_and_drop() {
    // Case 1: Direct detach `set_ime_allowed(false)` panics -> close/Drop retries.
    for explicit_close in [true, false] {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform.clone()));
        let handle = owner.handle();

        let store = InMemoryTextStore::new("hi");
        let tok = handle.attach(TextInputClient::new(store)).expect("attach");
        assert!(platform.allowed.get());

        *platform.on_disable.borrow_mut() = Some(Rc::new(|call_num| {
            assert!(call_num != 1, "disable-panic");
        }));

        let failed = catch_unwind(AssertUnwindSafe(|| {
            let _ = handle.detach(tok);
        }));
        let err = failed.expect_err("first set_ime_allowed(false) panic must propagate");
        assert_eq!(payload_text(err.as_ref()), Some("disable-panic"));
        assert_eq!(platform.disable_calls.get(), 1);
        assert!(
            platform.allowed.get(),
            "platform IME stays enabled after panicking detach"
        );

        drop(handle);
        if explicit_close {
            owner.close();
        } else {
            drop(owner);
        }

        assert_eq!(
            platform.disable_calls.get(),
            2,
            "explicit_close={explicit_close}: close/Drop must retry set_ime_allowed(false)"
        );
        assert!(
            !platform.allowed.get(),
            "explicit_close={explicit_close}: platform IME must be disabled after teardown"
        );
    }

    // Case 2: Outer `detach(t1)`'s `set_ime_allowed(false)` reentrantly attaches `s2`
    // and catches a panicking `detach(t2)` (leaving IME enabled and `active == None`),
    // then returns normally. The stale outer disable must not clear
    // `platform_may_be_enabled`, so close/Drop still retries `set_ime_allowed(false)`.
    for explicit_close in [true, false] {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform.clone()));
        let handle = owner.handle();

        let s1 = InMemoryTextStore::new("1");
        let s2 = InMemoryTextStore::new("2");
        let t1 = handle.attach(TextInputClient::new(s1)).expect("attach s1");

        let handle_cb = handle.clone();
        let s2_cb = Rc::clone(&s2);
        *platform.on_disable.borrow_mut() = Some(Rc::new(move |call_num| {
            if call_num == 1 {
                let t2 = handle_cb
                    .attach(TextInputClient::new(s2_cb.clone()))
                    .expect("reentrant attach s2");
                let inner = catch_unwind(AssertUnwindSafe(|| {
                    let _ = handle_cb.detach(t2);
                }));
                assert_eq!(
                    payload_text(inner.expect_err("inner detach must panic").as_ref()),
                    Some("inner-disable-panic")
                );
            } else if call_num == 2 {
                panic!("inner-disable-panic");
            }
        }));

        let _ = handle.detach(t1).expect("outer detach returns normally");
        assert_eq!(platform.disable_calls.get(), 2);

        drop(handle);
        if explicit_close {
            owner.close();
        } else {
            drop(owner);
        }

        assert_eq!(
            platform.disable_calls.get(),
            3,
            "explicit_close={explicit_close}: stale outer disable must not clear platform_may_be_enabled"
        );
        assert!(
            !platform.allowed.get(),
            "explicit_close={explicit_close}: teardown must disable platform IME"
        );
    }
}

#[test]
fn debug_fmt_releases_borrows_before_formatter_write() {
    struct ReenteringWriter {
        on_write: Option<Box<dyn FnOnce()>>,
    }

    impl std::fmt::Write for ReenteringWriter {
        fn write_str(&mut self, s: &str) -> std::fmt::Result {
            // Fire during `finish_non_exhaustive()` (".."), when any `.field(...)`
            // temporary `Ref` borrow in the chained expression would still be live.
            if s.contains("..")
                && let Some(cb) = self.on_write.take()
            {
                cb();
            }
            Ok(())
        }
    }

    // HapticsHost::fmt must release queue/mailbox/observers borrows before writing.
    {
        let clock = Rc::new(ManualClock::new());
        let binding = GestureBinding::with_clock(clock);
        let fake = Rc::new(FakeHaptics::new());
        let actuator: Rc<dyn PlatformHaptics> = fake;
        let host = Rc::new(
            HapticsHost::builder(&binding, move || Some(Rc::clone(&actuator)))
                .frame_requester(|| {})
                .refresh_period(|| Some(Duration::from_millis(10)))
                .deadline_factor(NonZeroU32::new(2).expect("nonzero"))
                .build(),
        );
        let handle = host.handle();
        let _observer = handle.observe(|_, _| {});
        let outcome = handle.perform(
            HapticFeedback::LightImpact,
            HapticRequest::new(HapticTiming::FramePresented),
        );
        assert!(matches!(outcome, HapticOutcome::Queued(_)));

        let host_cb = Rc::clone(&host);
        let mut writer = ReenteringWriter {
            on_write: Some(Box::new(move || {
                // Mutably borrows `queue`, `mailbox`, and `observers`.
                host_cb.withdraw();
            })),
        };
        write!(&mut writer, "{host:?}").expect("HapticsHost Debug must not hold RefCell borrows");
        assert!(
            writer.on_write.is_none(),
            "ReenteringWriter hook must have fired during finish_non_exhaustive"
        );
    }

    // TextInputOwner::fmt must release state/backend borrows before writing.
    {
        let platform = PushPlatform::new();
        let owner = TextInputOwner::new(TextInputBackend::Push(platform));
        let owner_cb = Rc::clone(&owner);
        let mut writer = ReenteringWriter {
            on_write: Some(Box::new(move || {
                // Mutably borrows both `self.state` and `self.backend`.
                owner_cb.close();
            })),
        };
        write!(&mut writer, "{owner:?}")
            .expect("TextInputOwner Debug must not hold RefCell borrows");
        assert!(
            writer.on_write.is_none(),
            "ReenteringWriter hook must have fired during finish_non_exhaustive"
        );
    }
}

#[test]
fn haptics_next_wake_releases_queue_borrow_before_clock_epoch() {
    struct ReenteringClock {
        inner: ManualClock,
        on_epoch: RefCell<Option<Box<dyn FnOnce()>>>,
    }

    impl std::fmt::Debug for ReenteringClock {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("ReenteringClock").finish_non_exhaustive()
        }
    }

    impl MonotonicClock for ReenteringClock {
        fn now(&self) -> web_time::Instant {
            self.inner.now()
        }

        fn epoch(&self) -> web_time::Instant {
            if let Some(cb) = self.on_epoch.borrow_mut().take() {
                cb();
            }
            self.inner.epoch()
        }
    }

    let clock = Rc::new(ReenteringClock {
        inner: ManualClock::new(),
        on_epoch: RefCell::new(None),
    });
    let binding = GestureBinding::with_clock(clock.clone());
    let fake = Rc::new(FakeHaptics::new());
    let actuator: Rc<dyn PlatformHaptics> = fake;
    let host = Rc::new(
        HapticsHost::builder(&binding, move || Some(Rc::clone(&actuator)))
            .frame_requester(|| {})
            .refresh_period(|| Some(Duration::from_millis(10)))
            .deadline_factor(NonZeroU32::new(2).expect("nonzero"))
            .build(),
    );
    let handle = host.handle();

    let outcome = handle.perform(
        HapticFeedback::LightImpact,
        HapticRequest::new(HapticTiming::FramePresented),
    );
    assert!(matches!(outcome, HapticOutcome::Queued(_)));

    let host_cb = Rc::clone(&host);
    *clock.on_epoch.borrow_mut() = Some(Box::new(move || {
        // Re-enters `state.queue.borrow_mut()` inside `MonotonicClock::epoch()`.
        host_cb.set_visible(false);
    }));

    let _wake = host.next_wake();
    assert!(
        host.next_wake().is_none(),
        "set_visible(false) inside epoch() must drain the queue without BorrowMutError"
    );
}
